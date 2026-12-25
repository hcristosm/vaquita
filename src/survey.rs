//! Searches a folder with a sequence of ZTF difference images and their PSFs.

use crate::known::Track;
use crate::synth::Rng;
use crate::{
    Candidate, Frame, Part, Psf, Stack, fits, prep, psi_phi, threads, velocity_grid, wcs::Wcs,
};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DIFF: &str = "scimrefdiffimg.fits.fz";
/// Side of the blocks searched one at a time, to bound memory.
const BLOCK: usize = 1024;
const RADIUS: f64 = 5.0;

pub struct Options {
    pub vx: (f64, f64),
    pub vy: (f64, f64),
    pub step: f64,
    pub min_lh: f32,
    /// x0, y0, x1, y1 in the reference frame.
    pub area: Option<[usize; 4]>,
    /// Shuffle the images over the exposure times: no real object adds up, so
    /// everything found is false. Bright objects still leave some light behind,
    /// which makes this a pessimistic control.
    pub null: bool,
    /// Use the GPU if there is one; the CPU gives the same result.
    pub gpu: bool,
}

impl Default for Options {
    fn default() -> Self {
        let (vx, vy) = ((600.0, 950.0), (-350.0, 400.0));
        Self { vx, vy, step: 1.0, min_lh: 6.5, area: None, null: false, gpu: true }
    }
}

pub struct Detection {
    pub found: Candidate,
    pub ra: f64,
    pub dec: f64,
    /// Sky motion in arcsec/h, the first one times cos(dec).
    pub rate: (f64, f64),
    pub mag: f64,
    pub parts: Vec<Part>,
}

impl Detection {
    /// Seen in every third of the sequence, where predicted and equally bright.
    pub fn consistent(&self) -> bool {
        self.parts.iter().all(|p| {
            let noise = p.flux / p.lh;
            let slack = (3.0 * noise).hypot(0.3 * self.found.flux);
            p.lh >= 2.5 && p.dx.hypot(p.dy) <= 1.5 && (p.flux - self.found.flux).abs() <= slack
        })
    }
}

pub(crate) struct Exposure {
    pub(crate) path: PathBuf,
    psf: Psf,
    pub(crate) jd: f64,
    zero_point: f64,
    pub(crate) wcs: Wcs,
    /// Background and noise, measured on the whole image the first time.
    // ponytail: one value per image. Blocks of 256 px differed by up to 7% in the
    // frame measured; use a coarse map if a field shows stronger gradients.
    level: OnceLock<(f32, f32)>,
}

pub struct Sequence {
    pub(crate) exposures: Vec<Exposure>,
    reference: usize,
    pub w: usize,
    pub h: usize,
}

/// Runs `f` over the items on all cores, keeping the order.
pub(crate) fn parallel<T: Sync, R: Send>(
    items: &[T],
    f: impl Fn(&T) -> Result<R, String> + Sync,
) -> Result<Vec<R>, String> {
    let chunk = items.len().div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        let f = &f;
        let jobs: Vec<_> = items
            .chunks(chunk)
            .map(|c| s.spawn(move || c.iter().map(f).collect::<Result<Vec<R>, String>>()))
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for j in jobs {
            out.extend(j.join().unwrap()?);
        }
        Ok(out)
    })
}

impl Sequence {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.to_string_lossy().ends_with(DIFF))
            .collect();
        paths.sort();
        if paths.len() < 6 {
            return Err(format!("{}: {} exposures, need 6", dir.display(), paths.len()));
        }
        let loaded = parallel(&paths, |path| {
            let (header, w, h) = fits::read_header(path)?;
            let psf = path.to_string_lossy().replace(DIFF, "diffimgpsf.fits");
            let e = Exposure {
                path: path.clone(),
                psf: Psf::from_image(&fits::read(psf)?)?,
                jd: header.get::<f64>("OBSJD")? + header.get::<f64>("EXPTIME")? / 172_800.0,
                zero_point: header.get("MAGZP")?,
                wcs: Wcs::new(&header)?,
                level: OnceLock::new(),
            };
            Ok((e, w, h))
        })?;
        let (w, h) = (loaded[0].1, loaded[0].2);
        if loaded.iter().any(|l| (l.1, l.2) != (w, h)) {
            return Err("exposures have different sizes".into());
        }
        let mut exposures: Vec<Exposure> = loaded.into_iter().map(|l| l.0).collect();
        exposures.sort_by(|a, b| a.jd.total_cmp(&b.jd));
        let reference = exposures.len() / 2;
        Ok(Self { exposures, reference, w, h })
    }

    pub(crate) fn reference(&self) -> &Exposure {
        &self.exposures[self.reference]
    }

    /// Mid-exposure Julian date (UTC) of the reference frame.
    pub fn epoch(&self) -> f64 {
        self.reference().jd
    }

    pub fn len(&self) -> usize {
        self.exposures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.exposures.is_empty()
    }

    /// Half the length of the sequence, hours.
    pub fn half_span(&self) -> f64 {
        let t = self.times();
        (t[t.len() - 1] - t[0]) * 12.0
    }

    /// Sky position of the centre of the reference frame.
    pub fn centre(&self) -> (f64, f64) {
        self.reference().wcs.to_sky(self.w as f64 / 2.0, self.h as f64 / 2.0)
    }

    /// Sky positions of the corners of the reference frame, in order around it.
    pub fn corners(&self) -> [(f64, f64); 4] {
        let (w, h) = (self.w as f64, self.h as f64);
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| self.reference().wcs.to_sky(x, y))
    }

    /// For each track that starts inside the reference frame, the share of its
    /// path that falls on pixels with data; None for the others.
    pub fn coverage(&self, tracks: &[Track]) -> Result<Vec<Option<f64>>, String> {
        let e = self.reference();
        let image = fits::read(&e.path)?;
        let half = self.half_span();
        let pixel = |t: &Track, hours: f64| {
            let dec = t.dec + t.rate.1 * hours / 3600.0;
            let ra = t.ra + t.rate.0 * hours / 3600.0 / t.dec.to_radians().cos();
            let (x, y) = e.wcs.to_pixel(ra, dec);
            let inside = x > -0.5 && y > -0.5 && x < self.w as f64 - 0.5 && y < self.h as f64 - 0.5;
            inside.then(|| y.round() as usize * self.w + x.round() as usize)
        };
        let steps = 40;
        Ok(tracks
            .iter()
            .map(|t| {
                pixel(t, 0.0)?;
                let at = |i| pixel(t, half * (2.0 * i as f64 / steps as f64 - 1.0));
                let good = |i: &i32| at(*i).is_some_and(|k| image.data[k].is_finite());
                Some((0..=steps).filter(good).count() as f64 / (steps + 1) as f64)
            })
            .collect())
    }

    fn times(&self) -> Vec<f64> {
        self.exposures.iter().map(|e| e.jd - self.epoch()).collect()
    }

    pub fn velocities(&self, o: &Options) -> Vec<(f64, f64)> {
        let t = self.times();
        velocity_grid(o.vx, o.vy, t[t.len() - 1] - t[0], o.step)
    }

    /// Calls `progress` before the first block and after each one, with the
    /// blocks done, all of them (x0, y0, x1, y1) and what the last one found.
    pub fn search(
        &self,
        o: &Options,
        mut progress: impl FnMut(usize, &[[usize; 4]], &[Detection]),
    ) -> Result<Vec<Detection>, String> {
        let grid = self.velocities(o);
        let [ax, ay, bx, by] = o.area.unwrap_or([0, 0, self.w, self.h]);
        let (bx, by) = (bx.min(self.w), by.min(self.h));
        if ax >= bx || ay >= by {
            return Err("empty search area".into());
        }
        let blocks: Vec<[usize; 4]> = (ay..by)
            .step_by(BLOCK)
            .flat_map(|y| {
                (ax..bx)
                    .step_by(BLOCK)
                    .map(move |x| [x, y, (x + BLOCK).min(bx), (y + BLOCK).min(by)])
            })
            .collect();
        let mut order: Vec<usize> = (0..self.len()).collect();
        if o.null {
            let mut rng = Rng(1);
            for i in (1..order.len()).rev() {
                order.swap(i, (rng.uniform() * (i + 1) as f64) as usize);
            }
        }
        #[cfg(feature = "gpu")]
        let mut gpu = match o.gpu.then(crate::gpu::Gpu::new) {
            Some(Ok(g)) => {
                eprintln!("searching on the GPU: {}", g.name);
                Some(g)
            }
            Some(Err(e)) => {
                eprintln!("searching on the CPU: {e}");
                None
            }
            None => None,
        };
        let mut best = |s: &Stack| {
            #[cfg(feature = "gpu")]
            if let Some(g) = &gpu {
                match g.search(s, &grid, o.min_lh) {
                    Ok(found) => return found,
                    Err(e) => eprintln!("GPU failed, going on with the CPU: {e}"),
                }
                gpu = None;
            }
            s.search(&grid, o.min_lh)
        };
        progress(0, &blocks, &[]);
        let mut out = Vec::new();
        for (n, b) in blocks.iter().enumerate() {
            let new = self.search_block(o, &mut best, &order, *b)?;
            progress(n + 1, &blocks, &new);
            out.extend(new);
        }
        out.sort_by(|a, b| b.found.lh.total_cmp(&a.found.lh));
        Ok(out)
    }

    fn search_block(
        &self,
        o: &Options,
        search: &mut dyn FnMut(&Stack) -> Vec<Candidate>,
        order: &[usize],
        [x0, y0, x1, y1]: [usize; 4],
    ) -> Result<Vec<Detection>, String> {
        let t = self.times();
        let zero = self.reference();
        // Distortion changes the offset by a small fraction of a pixel in a block.
        let (cx, cy) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
        let (ra, dec) = zero.wcs.to_sky(cx, cy);
        let offset: Vec<(f64, f64)> = order
            .iter()
            .map(|&i| {
                let (x, y) = self.exposures[i].wcs.to_pixel(ra, dec);
                (x - cx, y - cy)
            })
            .collect();

        // Room for objects that start in the block to leave it.
        let max = |v: &mut dyn Iterator<Item = f64>| v.fold(0.0, |m: f64, x| m.max(x.abs()));
        let speed = max(&mut [o.vx.0, o.vx.1, o.vy.0, o.vy.1].into_iter());
        let drift = max(&mut offset.iter().flat_map(|o| [o.0, o.1]));
        let reach = speed * max(&mut t.iter().copied()) + drift;
        let margin =
            reach.ceil() as usize + self.exposures.iter().map(|e| e.psf.half).max().unwrap();
        let (w, h) = (x1 - x0 + 2 * margin, y1 - y0 + 2 * margin);

        let layers = parallel(order, |&i| {
            let e = &self.exposures[i];
            let rows = y0.saturating_sub(margin)..(y1 + margin).min(self.h);
            let (data, (m, s)) = match e.level.get() {
                Some(level) => (fits::read_rows(&e.path, rows.clone())?.data, *level),
                None => {
                    let mut data = fits::read(&e.path)?.data;
                    let level = prep::median_sigma(data.iter().copied())
                        .ok_or("image has no usable noise estimate")?;
                    data.truncate(rows.end * self.w);
                    data.drain(..rows.start * self.w);
                    (data, *e.level.get_or_init(|| level))
                }
            };
            // Same flux scale as the reference frame.
            let gain = 10f64.powf(-0.4 * (e.zero_point - zero.zero_point)) as f32;
            let mut sci = vec![f32::NAN; w * h];
            let (a, b) = (x0.saturating_sub(margin), (x1 + margin).min(self.w));
            for (y, row) in rows.zip(data.chunks_exact(self.w)) {
                let to = (y + margin - y0) * w + a + margin - x0;
                for (c, v) in sci[to..].iter_mut().zip(&row[a..b]) {
                    *c = (v - m) * gain;
                }
            }
            let var = vec![s * s * (gain * gain); w * h];
            let f = Frame { t: 0.0, offset: (0.0, 0.0), sci, var };
            Ok(psi_phi(w, h, &f, &e.psf))
        })?;
        let (psi, phi) = layers.into_iter().unzip();
        let mut stack = Stack { w, h, t, offset, psi, phi };
        stack.remove_static(self.len() / 3);

        let raw = search(&stack);
        let kept = stack.declutter(&raw, RADIUS, o.min_lh);
        let own = |c: &&Candidate| {
            (margin..margin + x1 - x0).contains(&c.x) && (margin..margin + y1 - y0).contains(&c.y)
        };
        Ok(kept
            .iter()
            .filter(own)
            .map(|c| {
                let found = Candidate { x: c.x + x0 - margin, y: c.y + y0 - margin, ..*c };
                let (x, y) = (found.x as f64, found.y as f64);
                let (ra, dec) = zero.wcs.to_sky(x, y);
                let (ra2, dec2) = zero.wcs.to_sky(x + c.vx / 24.0, y + c.vy / 24.0);
                let turn = (ra2 - ra + 540.0).rem_euclid(360.0) - 180.0;
                Detection {
                    found,
                    ra,
                    dec,
                    rate: (turn * dec.to_radians().cos() * 3600.0, (dec2 - dec) * 3600.0),
                    mag: zero.zero_point - 2.5 * (c.flux as f64).log10(),
                    parts: stack.split(c, 3),
                }
            })
            .collect())
    }
}
