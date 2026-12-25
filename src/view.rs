//! Images for a person to judge candidates: a small view of the reference frame
//! and cutouts that follow each candidate.

use crate::prep::median_sigma;
use crate::survey::{Sequence, parallel};
use crate::{Candidate, fits};
use std::ops::Range;

/// Pixels on each side of the candidate.
const REACH: isize = 17;
/// Side of a cutout, px.
pub const SIDE: usize = 2 * REACH as usize + 1;

/// Cutouts of one candidate, always centred on where it should be.
// ponytail: about 2 MB per candidate and 133 exposures, kept in memory; compute
// them on demand if someone reviews thousands at once.
#[derive(Default)]
pub struct Stamps {
    /// Per exposure: signal over noise as observed.
    raw: Vec<Vec<f32>>,
    /// Per exposure: the same without what stays still, times its weight, and the
    /// weight. No data is 0 and 0.
    clean: Vec<Vec<(f32, f32)>>,
}

impl Stamps {
    pub fn single(&self, exposure: usize) -> &[f32] {
        &self.raw[exposure]
    }

    /// Signal over noise of the exposures added together; NaN without data.
    pub fn sum(&self, exposures: Range<usize>) -> Vec<f32> {
        let mut sum = vec![(0.0, 0.0); SIDE * SIDE];
        for e in &self.clean[exposures] {
            for (s, v) in sum.iter_mut().zip(e) {
                *s = (s.0 + v.0, s.1 + v.1);
            }
        }
        sum.iter().map(|s| s.0 / s.1.sqrt()).collect()
    }
}

impl Sequence {
    /// The reference frame averaged in squares of `bin` pixels: width, height and
    /// signal over the noise of one pixel, NaN where most pixels have no data.
    pub fn thumbnail(&self, bin: usize) -> Result<(usize, usize, Vec<f32>), String> {
        let image = fits::read(&self.reference().path)?;
        let (m, s) = median_sigma(image.data.iter().copied()).ok_or("image has no noise")?;
        let (w, h) = (self.w / bin, self.h / bin);
        let mean = |i: usize| {
            let (x0, y0) = (i % w * bin, i / w * bin);
            let rows = (y0..y0 + bin).map(|y| &image.data[y * self.w + x0..][..bin]);
            let (sum, n) = rows
                .flatten()
                .filter(|v| v.is_finite())
                .fold((0.0, 0), |(sum, n), v| (sum + (v - m) / s, n + 1));
            if 2 * n > bin * bin { sum / n as f32 } else { f32::NAN }
        };
        Ok((w, h, (0..w * h).map(mean).collect()))
    }

    /// Cutouts of each candidate in all exposures. Calls `tick` once per exposure.
    pub fn stamps(
        &self,
        candidates: &[Candidate],
        tick: impl Fn() + Sync,
    ) -> Result<Vec<Stamps>, String> {
        let first = self.exposures[0].jd - self.epoch();
        let last = self.exposures[self.len() - 1].jd - self.epoch();
        let far = first.abs().max(last);
        // Sky region that a cutout crosses, relative to the candidate.
        let regions: Vec<(isize, isize)> = candidates
            .iter()
            .map(|c| [c.vx, c.vy].map(|v| (v.abs() * far).ceil() as isize + REACH + 1).into())
            .collect();
        let crops = parallel(&self.exposures, |e| {
            let image = fits::read(&e.path)?;
            let (m, s) = median_sigma(image.data.iter().copied()).ok_or("image has no noise")?;
            let (w, h) = (image.w as isize, image.h as isize);
            let out = candidates.iter().zip(&regions).map(|(c, &(rx, ry))| {
                let (x, y) = (c.x as f64, c.y as f64);
                let (ra, dec) = self.reference().wcs.to_sky(x, y);
                let (px, py) = e.wcs.to_pixel(ra, dec);
                let still = ((px + 0.5).floor() as isize, (py + 0.5).floor() as isize);
                let t = e.jd - self.epoch();
                let now = (
                    (px + c.vx * t + 0.5).floor() as isize - still.0,
                    (py + c.vy * t + 0.5).floor() as isize - still.1,
                );
                let mut crop = Vec::with_capacity(((2 * rx + 1) * (2 * ry + 1)) as usize);
                for y in still.1 - ry..=still.1 + ry {
                    for x in still.0 - rx..=still.0 + rx {
                        let inside = x >= 0 && y >= 0 && x < w && y < h;
                        crop.push(if inside {
                            (image.data[(y * w + x) as usize] - m) / s
                        } else {
                            f32::NAN
                        });
                    }
                }
                (now, crop)
            });
            let out: Vec<_> = out.collect();
            tick();
            Ok(out)
        })?;
        let numbers: Vec<usize> = (0..candidates.len()).collect();
        parallel(&numbers, |&k| {
            let (rx, ry) = regions[k];
            let still: Vec<(f32, f32)> = (0..((2 * rx + 1) * (2 * ry + 1)) as usize)
                .map(|i| median_sigma(crops.iter().map(|e| e[k].1[i])).unwrap_or((0.0, 1.0)))
                .collect();
            let mut out = Stamps::default();
            for e in &crops {
                let ((dx, dy), crop) = &e[k];
                let (mut raw, mut clean) = (Vec::new(), Vec::new());
                for y in ry + dy - REACH..=ry + dy + REACH {
                    for x in rx + dx - REACH..=rx + dx + REACH {
                        let i = (y * (2 * rx + 1) + x) as usize;
                        let weight = still[i].1.max(1.0).powi(-2);
                        raw.push(crop[i]);
                        clean.push(if crop[i].is_finite() {
                            ((crop[i] - still[i].0) * weight, weight)
                        } else {
                            (0.0, 0.0)
                        });
                    }
                }
                out.raw.push(raw);
                out.clean.push(clean);
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_grows_with_root_n_and_keeps_gaps() {
        let mut one = vec![(1.0, 1.0); SIDE * SIDE];
        one[7] = (0.0, 0.0);
        let s = Stamps { raw: vec![], clean: vec![one; 9] };
        assert_eq!(s.sum(0..4)[0], 2.0);
        assert_eq!(s.sum(0..9)[0], 3.0);
        assert!(s.sum(0..9)[7].is_nan());
    }
}
