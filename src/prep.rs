//! From a difference image to a frame ready for psi/phi.

use crate::{Frame, Stack, threads};

/// Median and robust sigma (1.4826 MAD) of the finite values.
pub fn median_sigma(values: impl Iterator<Item = f32>) -> Option<(f32, f32)> {
    let mut v: Vec<f32> = values.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    let mid = v.len() / 2;
    let m = *v.select_nth_unstable_by(mid, f32::total_cmp).1;
    v.iter_mut().for_each(|x| *x = (*x - m).abs());
    let s = 1.4826 * *v.select_nth_unstable_by(mid, f32::total_cmp).1;
    (s > 0.0).then_some((m, s))
}

/// Subtracts the background and estimates the noise, which ZTF does not provide.
// ponytail: one value per image. Blocks of 256 px differed by up to 7% in the
// frame measured; use a coarse map if a field shows stronger gradients.
pub fn frame(t: f64, mut sci: Vec<f32>) -> Result<Frame, String> {
    let (m, s) = median_sigma(sci.iter().copied()).ok_or("image has no usable noise estimate")?;
    sci.iter_mut().for_each(|x| *x -= m);
    let var = vec![s * s; sci.len()];
    Ok(Frame { t, offset: (0.0, 0.0), sci, var })
}

impl Stack {
    /// Removes what stays still. At each sky position, the values of
    /// psi/sqrt(phi) through the sequence give a median, the constant residual of
    /// a star, and a scatter, how badly that star subtracts. The first is
    /// subtracted and the second lowers the weight of the position. A moving
    /// object is over any position for a few frames only and barely changes them.
    ///
    /// Also accounts for noise correlated between pixels. Positions with fewer
    /// than `min_frames` measurements are dropped.
    // ponytail: scatter never goes below 1, which costs some depth where the
    // per-frame noise is overestimated; fit it if that becomes the limit.
    pub fn remove_static(&mut self, min_frames: usize) {
        let (w, h) = (self.w as isize, self.h as isize);
        let shifts = self.shifts((0.0, 0.0));
        let rows = self.h.div_ceil(threads());
        // (median, scatter) per reference pixel.
        let mut map = vec![(0f32, f32::INFINITY); self.w * self.h];
        let (psi, phi) = (&self.psi, &self.phi);
        std::thread::scope(|s| {
            for (n, part) in map.chunks_mut(rows * self.w).enumerate() {
                let shifts = &shifts;
                s.spawn(move || {
                    let mut z = Vec::with_capacity(shifts.len());
                    for (k, out) in part.iter_mut().enumerate() {
                        let (x, y) = (k as isize % w, (n * rows) as isize + k as isize / w);
                        z.clear();
                        for (i, &(dx, dy)) in shifts.iter().enumerate() {
                            let (x, y) = (x + dx, y + dy);
                            if x >= 0 && y >= 0 && x < w && y < h {
                                let j = (y * w + x) as usize;
                                if phi[i][j] > 0.0 {
                                    z.push(psi[i][j] / phi[i][j].sqrt());
                                }
                            }
                        }
                        if z.len() >= min_frames
                            && let Some((m, s)) = median_sigma(z.iter().copied())
                        {
                            *out = (m, s.max(1.0));
                        }
                    }
                });
            }
        });
        for (i, &(dx, dy)) in shifts.iter().enumerate() {
            for y in 0..h {
                for x in 0..w {
                    let j = (y * w + x) as usize;
                    let (rx, ry) = (x - dx, y - dy);
                    let inside = rx >= 0 && ry >= 0 && rx < w && ry < h;
                    let (m, s) =
                        if inside { map[(ry * w + rx) as usize] } else { (0.0, f32::INFINITY) };
                    let phi = self.phi[i][j];
                    // An infinite scatter leaves psi = phi = 0: no data.
                    self.psi[i][j] = (self.psi[i][j] - m * phi.sqrt()) / (s * s);
                    self.phi[i][j] = phi / (s * s);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::synth::{Object, Rng, sequence};
    use crate::{Psf, Stack, velocity_grid};

    #[test]
    fn star_residual_goes_and_asteroid_stays() {
        let star = Object { x: 40.0, y: 32.0, vx: 0.0, vy: 0.0, snr: 1.0 };
        let o = Object { x: 36.0, y: 30.0, vx: 500.0, vy: 0.0, snr: 3.0 };
        let mut rng = Rng(11);
        let mut frames = sequence(80, 64, 60, 0.06, 0.85, &[o], &mut rng);
        for f in &mut frames {
            // Constant residual of SNR 20 that varies by 5 from frame to frame.
            let snr = 20.0 + 5.0 * rng.normal();
            Object { snr, ..star }.add_to(&mut f.sci, 80, f.t, 0.85, 1.0);
        }
        let mut s = Stack::new(80, 64, &frames, &Psf::gaussian(0.85));
        let grid = velocity_grid((200.0, 800.0), (-300.0, 300.0), 0.06, 1.0);
        let before = s.declutter(&s.search(&grid, 7.0), 5.0, 7.0);
        s.remove_static(20);
        let after = s.declutter(&s.search(&grid, 7.0), 5.0, 7.0);
        assert!(!o.matches(&before[0], 0.06), "the star must be a problem: {before:?}");
        assert_eq!(after.len(), 1, "{after:?}");
        assert!(o.matches(&after[0], 0.06), "{after:?}");
    }
}
