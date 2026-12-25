//! Shift-and-stack search for faint moving objects.
//!
//! The psi/phi formulation follows Whidden et al. (2019), see REFERENCES.md:
//! psi = (science/variance) correlated with the PSF, phi = (1/variance)
//! correlated with PSF^2. Along a trajectory, LH = sum(psi)/sqrt(sum(phi)) is
//! the detection significance and sum(psi)/sum(phi) is the flux.

pub mod fetch;
pub mod fits;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod known;
pub mod prep;
pub mod survey;
pub mod synth;
pub mod view;
pub mod wcs;

use std::thread;

/// One exposure. `t` is in days from the reference epoch. NaN in `sci` or a
/// non-positive `var` marks a pixel without data.
pub struct Frame {
    pub t: f64,
    /// Where pixel (0, 0) of the reference frame falls in this one, px.
    pub offset: (f64, f64),
    pub sci: Vec<f32>,
    pub var: Vec<f32>,
}

/// Square, odd-sized kernel, normalized to sum 1.
pub struct Psf {
    pub half: usize,
    pub data: Vec<f32>,
}

impl Psf {
    pub fn from_image(image: &fits::Image) -> Result<Self, String> {
        let sum: f32 = image.data.iter().sum();
        if image.w != image.h || image.w.is_multiple_of(2) || !(sum.is_finite() && sum > 0.0) {
            return Err("PSF must be square, odd-sized and have a positive sum".into());
        }
        Ok(Self { half: image.w / 2, data: image.data.iter().map(|v| v / sum).collect() })
    }

    pub fn gaussian(sigma: f64) -> Self {
        let half = (4.0 * sigma).ceil() as usize;
        let h = half as f64;
        let n = 2 * half + 1;
        let g = |i: usize| (-(i as f64 - h).powi(2) / (2.0 * sigma * sigma)).exp();
        let sum: f64 = (0..n).map(g).sum();
        let data = (0..n * n).map(|k| (g(k / n) * g(k % n) / (sum * sum)) as f32).collect();
        Self { half, data }
    }
}

/// Psi and phi images of a sequence, the input of the search.
pub struct Stack {
    pub w: usize,
    pub h: usize,
    pub t: Vec<f64>,
    pub offset: Vec<(f64, f64)>,
    pub psi: Vec<Vec<f32>>,
    pub phi: Vec<Vec<f32>>,
}

/// A candidate measured in part of the sequence: mean time, displacement from the
/// predicted position (px), significance and flux.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub t: f64,
    pub dx: f64,
    pub dy: f64,
    pub lh: f32,
    pub flux: f32,
}

/// A trajectory: position (px) at the reference epoch, velocity in px/day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub x: usize,
    pub y: usize,
    pub vx: f64,
    pub vy: f64,
    pub lh: f32,
    pub flux: f32,
}

fn threads() -> usize {
    thread::available_parallelism().map_or(1, |n| n.get())
}

impl Stack {
    pub fn new(w: usize, h: usize, frames: &[Frame], psf: &Psf) -> Self {
        assert!(w > 0 && h > 0 && !frames.is_empty(), "empty sequence");
        for f in frames {
            assert!(f.sci.len() == w * h && f.var.len() == w * h, "frame size");
        }
        let mut out: Vec<(Vec<f32>, Vec<f32>)> = vec![Default::default(); frames.len()];
        let chunk = frames.len().div_ceil(threads());
        thread::scope(|s| {
            for (o, f) in out.chunks_mut(chunk).zip(frames.chunks(chunk)) {
                s.spawn(move || {
                    for (o, f) in o.iter_mut().zip(f) {
                        *o = psi_phi(w, h, f, psf);
                    }
                });
            }
        });
        let (psi, phi) = out.into_iter().unzip();
        Self {
            w,
            h,
            t: frames.iter().map(|f| f.t).collect(),
            offset: frames.iter().map(|f| f.offset).collect(),
            psi,
            phi,
        }
    }

    /// Whole-pixel shift of a velocity in every frame, including the pointing
    /// offset: images are never resampled. Halves always round up, so a track is
    /// sampled the same way whichever direction it goes (as in KBMOD).
    fn shifts(&self, (vx, vy): (f64, f64)) -> Vec<(isize, isize)> {
        let px = |v: f64| (v + 0.5).floor() as isize;
        let frames = self.t.iter().zip(&self.offset);
        frames.map(|(t, o)| (px(vx * t + o.0), px(vy * t + o.1))).collect()
    }

    /// (sum psi, sum phi) along one trajectory, over the frames where `keep`.
    fn sums(
        &self,
        x: usize,
        y: usize,
        shifts: &[(isize, isize)],
        keep: impl Fn(usize, isize, isize) -> bool,
    ) -> (f32, f32) {
        let (mut psi, mut phi) = (0.0, 0.0);
        for (i, &(dx, dy)) in shifts.iter().enumerate() {
            let (px, py) = (x as isize + dx, y as isize + dy);
            let inside = px >= 0 && py >= 0 && px < self.w as isize && py < self.h as isize;
            if inside && keep(i, px, py) {
                let k = py as usize * self.w + px as usize;
                psi += self.psi[i][k];
                phi += self.phi[i][k];
            }
        }
        (psi, phi)
    }

    /// Tests every velocity from every pixel, keeps the best one per pixel and
    /// returns those with LH >= `min_lh`, best first.
    // ponytail: one result per pixel (KBMOD keeps 8), so the fainter of two objects
    // sharing a pixel at the reference epoch is lost; keep top-N if that matters.
    pub fn search(&self, velocities: &[(f64, f64)], min_lh: f32) -> Vec<Candidate> {
        assert!(min_lh > 0.0, "min_lh must be positive");
        let shifts: Vec<_> = velocities.iter().map(|&v| self.shifts(v)).collect();
        let rows = self.h.div_ceil(threads());
        let mut found: Vec<Candidate> = thread::scope(|s| {
            let jobs: Vec<_> = (0..self.h)
                .step_by(rows)
                .map(|y0| {
                    let shifts = &shifts;
                    s.spawn(move || {
                        (y0..(y0 + rows).min(self.h))
                            .flat_map(|y| self.search_row(y, velocities, shifts, min_lh))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        found.sort_by(|a, b| b.lh.total_cmp(&a.lh));
        found
    }

    fn search_row(
        &self,
        y: usize,
        velocities: &[(f64, f64)],
        shifts: &[Vec<(isize, isize)>],
        min_lh: f32,
    ) -> Vec<Candidate> {
        let w = self.w;
        let mut best = vec![(min_lh, u32::MAX, 0f32); w];
        let (mut psi, mut phi) = (vec![0f32; w], vec![0f32; w]);
        for (v, shifts) in shifts.iter().enumerate() {
            psi.fill(0.0);
            phi.fill(0.0);
            for (i, &(dx, dy)) in shifts.iter().enumerate() {
                let yy = y as isize + dy;
                if yy < 0 || yy >= self.h as isize || dx.unsigned_abs() >= w {
                    continue;
                }
                // Start pixels whose shifted column falls inside the image.
                let x0 = (-dx).max(0) as usize;
                let n = w - dx.unsigned_abs();
                let k = yy as usize * w + dx.max(0) as usize;
                for (a, b) in psi[x0..x0 + n].iter_mut().zip(&self.psi[i][k..k + n]) {
                    *a += b;
                }
                for (a, b) in phi[x0..x0 + n].iter_mut().zip(&self.phi[i][k..k + n]) {
                    *a += b;
                }
            }
            for ((b, &p), &f) in best.iter_mut().zip(&psi).zip(&phi) {
                let lh = if f > 0.0 { p / f.sqrt() } else { 0.0 };
                if lh >= b.0 {
                    *b = (lh, v as u32, p / f);
                }
            }
        }
        best.iter()
            .enumerate()
            .filter(|(_, b)| b.1 != u32::MAX)
            .map(|(x, &(lh, v, flux))| {
                let (vx, vy) = velocities[v as usize];
                Candidate { x, y, vx, vy, lh, flux }
            })
            .collect()
    }

    /// Collapses the many trajectories that touch the same object into one.
    ///
    /// Goes from best to worst and rescores each candidate without the frames
    /// where it passes within `radius` px of one already accepted. A lobe of a
    /// brighter object loses its signal; a real object that merely crosses it
    /// keeps most of its own.
    pub fn declutter(&self, sorted: &[Candidate], radius: f64, min_lh: f32) -> Vec<Candidate> {
        let r2 = (radius * radius) as isize;
        let mut accepted: Vec<Candidate> = Vec::new();
        let mut tracks: Vec<Vec<(isize, isize)>> = Vec::new();
        for c in sorted {
            let shifts = self.shifts((c.vx, c.vy));
            let (psi, phi) = self.sums(c.x, c.y, &shifts, |i, px, py| {
                tracks.iter().all(|t| {
                    let (dx, dy) = (px - t[i].0, py - t[i].1);
                    dx * dx + dy * dy > r2
                })
            });
            if phi > 0.0 && psi / phi.sqrt() >= min_lh {
                accepted.push(Candidate { lh: psi / phi.sqrt(), flux: psi / phi, ..*c });
                let at = |&(dx, dy): &(isize, isize)| (c.x as isize + dx, c.y as isize + dy);
                tracks.push(shifts.iter().map(at).collect());
            }
        }
        accepted.sort_by(|a, b| b.lh.total_cmp(&a.lh));
        accepted
    }

    /// Measures a candidate separately in `n` consecutive parts of the sequence,
    /// which share no image. The velocity is kept and the position refitted within
    /// 2 px, so noise alone comes out with LH around 2, not 0.
    pub fn split(&self, c: &Candidate, n: usize) -> Vec<Part> {
        let shifts = self.shifts((c.vx, c.vy));
        let total = self.t.len();
        (0..n)
            .map(|g| {
                let range = g * total / n..(g + 1) * total / n;
                let at = |dx: isize, dy: isize| {
                    let (x, y) = (c.x as isize + dx, c.y as isize + dy);
                    if x < 0 || y < 0 {
                        return (0.0, 0.0);
                    }
                    self.sums(x as usize, y as usize, &shifts, |i, _, _| range.contains(&i))
                };
                let lh = |(psi, phi): (f32, f32)| if phi > 0.0 { psi / phi.sqrt() } else { 0.0 };
                let near = (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (dx, dy)));
                let (dx, dy) =
                    near.max_by(|a, b| lh(at(a.0, a.1)).total_cmp(&lh(at(b.0, b.1)))).unwrap();
                let here = at(dx, dy);
                // Vertex of the parabola through the peak and its neighbours.
                let peak = |a: f32, b: f32, c: f32| {
                    let d = a - 2.0 * b + c;
                    if d < 0.0 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) as f64 } else { 0.0 }
                };
                let mid = lh(here);
                Part {
                    t: self.t[range.clone()].iter().sum::<f64>() / range.len() as f64,
                    dx: dx as f64 + peak(lh(at(dx - 1, dy)), mid, lh(at(dx + 1, dy))),
                    dy: dy as f64 + peak(lh(at(dx, dy - 1)), mid, lh(at(dx, dy + 1))),
                    lh: mid,
                    flux: if here.1 > 0.0 { here.0 / here.1 } else { 0.0 },
                }
            })
            .collect()
    }
}

/// Direct correlation with the PSF. Neighbours without data are skipped; a pixel
/// without data stays without data (psi = phi = 0).
fn psi_phi(w: usize, h: usize, f: &Frame, psf: &Psf) -> (Vec<f32>, Vec<f32>) {
    let good = |k: usize| f.sci[k].is_finite() && f.var[k].is_finite() && f.var[k] > 0.0;
    let ivar: Vec<f32> = (0..w * h).map(|k| if good(k) { 1.0 / f.var[k] } else { 0.0 }).collect();
    let weighted: Vec<f32> =
        (0..w * h).map(|k| if good(k) { f.sci[k] * ivar[k] } else { 0.0 }).collect();
    let (r, side) = (psf.half, 2 * psf.half + 1);
    let (mut psi, mut phi) = (vec![0f32; w * h], vec![0f32; w * h]);
    // Whole rows at a time, which the compiler turns into vector instructions.
    // Each pixel still adds its terms in the same order.
    for y in 0..h {
        let (a, b) = (&mut psi[y * w..][..w], &mut phi[y * w..][..w]);
        for yy in y.saturating_sub(r)..(y + r + 1).min(h) {
            let (data, inv) = (&weighted[yy * w..][..w], &ivar[yy * w..][..w]);
            for (k, &p) in psf.data[(yy + r - y) * side..][..side].iter().enumerate() {
                // Pixel x takes the data at x + k - r.
                let (to, from) = (r.saturating_sub(k), k.saturating_sub(r));
                let n = w.saturating_sub(to.max(from));
                if n == 0 {
                    continue;
                }
                let sums = a[to..to + n].iter_mut().zip(&mut b[to..to + n]);
                for ((a, b), (d, v)) in sums.zip(data[from..].iter().zip(&inv[from..])) {
                    *a += p * d;
                    *b += p * p * v;
                }
            }
        }
        for ((a, b), v) in a.iter_mut().zip(b).zip(&ivar[y * w..]) {
            if *v == 0.0 {
                (*a, *b) = (0.0, 0.0);
            }
        }
    }
    (psi, phi)
}

/// Regular velocity grid over a box in px/day. Neighbours end `step` px apart
/// after `span` days, so the grid follows the length of the sequence.
pub fn velocity_grid(
    (vx0, vx1): (f64, f64),
    (vy0, vy1): (f64, f64),
    span: f64,
    step: f64,
) -> Vec<(f64, f64)> {
    assert!(span > 0.0 && step > 0.0, "span and step must be positive");
    let axis = |a: f64, b: f64| {
        let n = ((b - a) * span / step).ceil().max(0.0) as usize;
        (0..=n).map(move |i| if n == 0 { a } else { a + (b - a) * i as f64 / n as f64 })
    };
    axis(vy0, vy1).flat_map(|vy| axis(vx0, vx1).map(move |vx| (vx, vy))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Object, Rng, sequence};

    fn small() -> (Stack, Vec<(f64, f64)>, Object) {
        let o = Object { x: 30.3, y: 24.6, vx: 310.0, vy: -170.0, snr: 4.0 };
        let mut frames = sequence(64, 48, 10, 0.05, 0.85, &[o], &mut Rng(7));
        // A dead column and an uneven background: masks and variance must matter.
        for f in &mut frames {
            for y in 0..48 {
                f.sci[y * 64 + 40] = f32::NAN;
                f.sci[y * 64 + 5] *= 3.0;
                f.var[y * 64 + 5] *= 9.0;
            }
        }
        let stack = Stack::new(64, 48, &frames, &Psf::gaussian(0.85));
        let grid = velocity_grid((0.0, 500.0), (-400.0, 400.0), 0.05, 1.0);
        (stack, grid, o)
    }

    #[test]
    fn row_search_matches_one_by_one_sums() {
        let (s, grid, _) = small();
        let fast = s.search(&grid, 1e-3);
        assert!(fast.len() > 3000);
        for c in &fast {
            let best = grid
                .iter()
                .map(|&v| s.sums(c.x, c.y, &s.shifts(v), |_, _, _| true))
                .filter(|&(_, phi)| phi > 0.0)
                .map(|(psi, phi)| psi / phi.sqrt())
                .fold(f32::MIN, f32::max);
            assert!((best - c.lh).abs() < 1e-4, "{c:?} vs {best}");
        }
    }

    #[test]
    fn recovers_object_and_removes_its_lobes() {
        let (s, grid, o) = small();
        let raw = s.search(&grid, 6.0);
        let kept = s.declutter(&raw, 5.0, 6.0);
        assert!(raw.len() > 1, "one object should show up at several pixels: {raw:?}");
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(o.matches(&kept[0], 0.05), "{kept:?}");
    }

    #[test]
    fn crossing_objects_both_survive() {
        let a = Object { x: 30.0, y: 30.0, vx: 600.0, vy: 0.0, snr: 8.0 };
        let b = Object { x: 32.0, y: 30.0, vx: 0.0, vy: 600.0, snr: 4.0 };
        let frames = sequence(64, 64, 20, 0.05, 0.85, &[a, b], &mut Rng(3));
        let s = Stack::new(64, 64, &frames, &Psf::gaussian(0.85));
        let grid = velocity_grid((-100.0, 700.0), (-100.0, 700.0), 0.05, 1.0);
        let kept = s.declutter(&s.search(&grid, 7.0), 5.0, 7.0);
        assert_eq!(kept.len(), 2, "{kept:?}");
        for o in [a, b] {
            assert!(kept.iter().any(|c| o.matches(c, 0.05)), "{o:?} {kept:?}");
        }
    }

    #[test]
    fn pointing_offsets_and_split() {
        // The camera drifts: the object is drawn where it falls in each frame.
        let o = Object { x: 40.0, y: 30.0, vx: 300.0, vy: 100.0, snr: 5.0 };
        let mut frames = sequence(96, 80, 30, 0.05, 0.85, &[], &mut Rng(5));
        for (i, f) in frames.iter_mut().enumerate() {
            f.offset = (0.4 * i as f64, -0.1 * i as f64);
            let seen = Object { x: o.x + f.offset.0, y: o.y + f.offset.1, ..o };
            seen.add_to(&mut f.sci, 96, f.t, 0.85, 1.0);
        }
        let s = Stack::new(96, 80, &frames, &Psf::gaussian(0.85));
        let grid = velocity_grid((0.0, 500.0), (-200.0, 200.0), 0.05, 1.0);
        let c = s.search(&grid, 10.0)[0];
        assert!(o.matches(&c, 0.05), "{c:?}");
        let parts = s.split(&c, 3);
        for p in &parts {
            assert!(p.lh > 9.0 && p.dx.hypot(p.dy) < 1.5, "{p:?}");
        }
        assert!(parts[0].t < -0.01 && parts[2].t > 0.01);
    }

    #[test]
    fn flux_is_unbiased_for_a_centred_source() {
        let o = Object { x: 20.0, y: 20.0, vx: 0.0, vy: 0.0, snr: 30.0 };
        let frames = sequence(41, 41, 20, 0.05, 0.85, &[o], &mut Rng(1));
        let s = Stack::new(41, 41, &frames, &Psf::gaussian(0.85));
        let c = s.search(&[(0.0, 0.0)], 5.0)[0];
        let truth = o.flux(0.85) as f32;
        assert_eq!((c.x, c.y), (20, 20));
        assert!((c.flux / truth - 1.0).abs() < 0.03, "{} vs {truth}", c.flux);
    }
}
