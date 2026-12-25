//! The search of `Stack::search` on a GPU of any vendor, through wgpu.
//!
//! The GPU only chooses the best velocity of each pixel. The LH and the flux
//! are computed again on the CPU, so they are the same numbers. The choice can
//! differ only between velocities whose LH ties within rounding.

use crate::{Candidate, Stack};
use std::future::Future;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

/// Velocities per dispatch, as in gpu.wgsl.
const BATCH: usize = 16;

pub struct Gpu {
    pub name: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    /// Largest strip of images sent at once, bytes.
    room: u64,
}

/// The futures of wgpu are ready at once outside the browser.
fn wait<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
        std::thread::yield_now();
    }
}

fn bytes(v: impl IntoIterator<Item = [[u8; 4]; 2]>) -> Vec<u8> {
    v.into_iter().flatten().flatten().collect()
}

impl Gpu {
    /// The fastest GPU of the computer, or the one whose name contains `VAQUITA_GPU`.
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let mut all = wait(instance.enumerate_adapters(wgpu::Backends::all()));
        let wanted = std::env::var("VAQUITA_GPU").unwrap_or_default().to_lowercase();
        // Software drivers are slower than the search on the CPU: only by name.
        all.retain(|a| {
            let i = a.get_info();
            let software = i.device_type == wgpu::DeviceType::Cpu && wanted.is_empty();
            !software && i.name.to_lowercase().contains(&wanted)
        });
        let rank = |a: &wgpu::Adapter| a.get_info().device_type != wgpu::DeviceType::DiscreteGpu;
        let adapter = all.into_iter().min_by_key(rank).ok_or("no GPU found")?;
        let (device, queue) = wait(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Without the guard against endless loops, which made it 2.3 times slower
        // on an NVIDIA card. The other checks stay.
        let checks = wgpu::ShaderRuntimeChecks {
            force_loop_bounding: false,
            ..wgpu::ShaderRuntimeChecks::checked()
        };
        let source = wgpu::include_wgsl!("gpu.wgsl");
        // SAFETY: every loop in gpu.wgsl counts up to a fixed number.
        let module = unsafe { device.create_shader_module_trusted(source, checks) };
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: None,
            compilation_options: Default::default(),
            cache: None,
        });
        match wait(scope.pop()) {
            Some(e) => Err(e.to_string()),
            None => {
                let limits = device.limits();
                let most = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
                let (name, room) = (adapter.get_info().name, most.min(512 << 20));
                Ok(Self { name, device, queue, pipeline, room })
            }
        }
    }

    /// Same as `Stack::search`.
    pub fn search(
        &self,
        s: &Stack,
        velocities: &[(f64, f64)],
        min_lh: f32,
    ) -> Result<Vec<Candidate>, String> {
        assert!(min_lh > 0.0, "min_lh must be positive");
        let shifts: Vec<_> = velocities.iter().map(|&v| s.shifts(v)).collect();
        // By exposure, then velocity. The batch is filled with shifts that leave the image.
        let count = shifts.len().next_multiple_of(BATCH);
        let away = (i32::MAX / 2) as isize;
        let table = (0..s.t.len()).flat_map(|i| {
            let shifts = &shifts;
            (0..count).map(move |v| {
                let (dx, dy) = shifts.get(v).map_or((away, away), |f| f[i]);
                [(dx as i32).to_ne_bytes(), (dy as i32).to_ne_bytes()]
            })
        });
        let table = bytes(table);

        // Strips of start rows, with the rows their trajectories reach.
        let reach = shifts.iter().flatten().map(|d| d.1.unsigned_abs()).max().unwrap_or(0);
        let fit = self.room as usize / (s.w * s.t.len() * 8);
        if fit <= 2 * reach {
            return Err("images do not fit in the GPU".into());
        }
        let mut found = Vec::new();
        for y0 in (0..s.h).step_by(fit - 2 * reach) {
            let y1 = (y0 + fit - 2 * reach).min(s.h);
            let oom = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let invalid = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let best = self.strip(s, &table, count, (y0, y1), reach, min_lh);
            let errors = [wait(invalid.pop()), wait(oom.pop())];
            if let Some(e) = errors.into_iter().flatten().next() {
                return Err(e.to_string());
            }
            for (k, b) in best?.as_chunks::<8>().0.iter().enumerate() {
                let v = u32::from_ne_bytes(b[4..].try_into().unwrap()) as usize;
                if v == 0 {
                    continue;
                }
                let (x, y, (vx, vy)) = (k % s.w, y0 + k / s.w, velocities[v - 1]);
                let (psi, phi) = s.sums(x, y, &shifts[v - 1], |_, _, _| true);
                let lh = psi / phi.sqrt();
                if lh >= min_lh {
                    found.push(Candidate { x, y, vx, vy, lh, flux: psi / phi });
                }
            }
        }
        found.sort_by(|a, b| b.lh.total_cmp(&a.lh));
        Ok(found)
    }

    /// LH and 1 + velocity of the best trajectory from each pixel of the rows `y0..y1`.
    fn strip(
        &self,
        s: &Stack,
        table: &[u8],
        count: usize,
        (y0, y1): (usize, usize),
        reach: usize,
        min_lh: f32,
    ) -> Result<Vec<u8>, String> {
        use wgpu::BufferUsages as Use;
        let (top, end) = (y0.saturating_sub(reach), (y1 + reach).min(s.h));
        let make = |size: usize, usage| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: size as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let layer = (end - top) * s.w * 8;
        let data = make(layer * s.t.len(), Use::STORAGE | Use::COPY_DST);
        for (i, (psi, phi)) in s.psi.iter().zip(&s.phi).enumerate() {
            let rows = top * s.w..end * s.w;
            let pairs = psi[rows.clone()].iter().zip(&phi[rows]);
            let pairs = bytes(pairs.map(|(a, b)| [a.to_ne_bytes(), b.to_ne_bytes()]));
            self.queue.write_buffer(&data, (i * layer) as u64, &pairs);
            // Sends it now, or the copies of all the images pile up in memory.
            self.queue.submit([]);
        }
        let shifts = make(table.len(), Use::STORAGE | Use::COPY_DST);
        self.queue.write_buffer(&shifts, 0, table);
        let size = (y1 - y0) * s.w * 8;
        let best = make(size, Use::STORAGE | Use::COPY_SRC);
        let back = make(size, Use::MAP_READ | Use::COPY_DST);
        let params = make(32, Use::UNIFORM | Use::COPY_DST);
        let buffers = [&params, &data, &shifts, &best];
        let entries: Vec<_> = (0..)
            .zip(buffers)
            .map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() })
            .collect();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let finish =
            || self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string());
        finish()?;

        // Short dispatches: systems reset a GPU that is busy for about 2 s, and
        // the screen freezes meanwhile. The size follows the speed of the GPU.
        let mut rows = 32;
        for first in (0..count).step_by(BATCH) {
            let mut y = y0;
            while y < y1 {
                let n = rows.min(y1 - y);
                let values = [s.w, end - top, s.t.len(), count, y - top, y - y0, first];
                // Slightly lower threshold: the exact one is applied on the CPU.
                let floor = min_lh * (1.0 - 1e-5);
                let values = values.map(|v| (v as u32).to_ne_bytes());
                let mut uniform = values.concat();
                uniform.extend(floor.to_ne_bytes());
                self.queue.write_buffer(&params, 0, &uniform);
                let start = Instant::now();
                let mut encoder = self.device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&self.pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(s.w.div_ceil(8) as u32, n.div_ceil(8) as u32, 1);
                }
                self.queue.submit([encoder.finish()]);
                finish()?;
                y += n;
                match start.elapsed() {
                    t if t < Duration::from_millis(50) && n == rows => rows *= 2,
                    t if t > Duration::from_millis(200) => rows = (rows / 2).max(8),
                    _ => {}
                }
            }
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&best, 0, &back, 0, size as u64);
        self.queue.submit([encoder.finish()]);
        back.map_async(wgpu::MapMode::Read, .., |_| {});
        finish()?;
        let view = back.get_mapped_range(..).map_err(|e| e.to_string())?;
        Ok(view.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Object, Rng, sequence};
    use crate::{Psf, velocity_grid};

    #[test]
    fn same_result_as_the_cpu() {
        let Ok(mut gpu) = Gpu::new() else {
            eprintln!("no GPU here, nothing was tested");
            return;
        };
        let o = Object { x: 30.3, y: 24.6, vx: 310.0, vy: -170.0, snr: 4.0 };
        // Sides that are not multiples of the group size, and a dead column.
        let (w, h) = (101, 83);
        let mut frames = sequence(w, h, 21, 0.05, 0.85, &[o], &mut Rng(7));
        for (i, f) in frames.iter_mut().enumerate() {
            f.offset = (0.3 * i as f64, -0.2 * i as f64);
            (0..h).for_each(|y| f.sci[y * w + 40] = f32::NAN);
        }
        let s = Stack::new(w, h, &frames, &Psf::gaussian(0.85));
        let grid = velocity_grid((0.0, 500.0), (-400.0, 400.0), 0.05, 1.0);
        assert!(!grid.len().is_multiple_of(BATCH));
        for min_lh in [1e-3, 4.0] {
            let cpu = s.search(&grid, min_lh);
            assert!(cpu.len() > 10);
            // All at once, then in strips of a few rows.
            for room in [512 << 20, (w * 21 * 8 * 50) as u64] {
                gpu.room = room;
                let mut found = gpu.search(&s, &grid, min_lh).unwrap();
                assert_eq!(found.len(), cpu.len());
                let mut cpu = cpu.clone();
                for v in [&mut found, &mut cpu] {
                    v.sort_by_key(|c| (c.y, c.x));
                }
                for (a, b) in found.iter().zip(&cpu) {
                    assert_eq!((a.x, a.y), (b.x, b.y));
                    assert!((a.lh / b.lh - 1.0).abs() < 1e-5, "{a:?} vs {b:?}");
                }
            }
        }
    }
}
