//! Synthetic sequences: unit Gaussian noise plus moving point sources.

use crate::{Candidate, Frame, Psf};

/// SplitMix64 (Steele, Lea & Flood 2014), seeded so every run is reproducible.
pub struct Rng(pub u64);

impl Rng {
    pub fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, (a, b): (f64, f64)) -> f64 {
        a + (b - a) * self.uniform()
    }

    /// Box & Muller (1958).
    pub fn normal(&mut self) -> f64 {
        let r = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        r * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

/// Position at the reference epoch (px), velocity (px/day) and the matched-filter
/// SNR it would have in one frame if centred on a pixel.
#[derive(Clone, Copy, Debug)]
pub struct Object {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub snr: f64,
}

impl Object {
    /// Total flux, in units of the per-pixel noise.
    pub fn flux(&self, psf_sigma: f64) -> f64 {
        let p2: f64 = Psf::gaussian(psf_sigma).data.iter().map(|&p| (p as f64).powi(2)).sum();
        self.snr / p2.sqrt()
    }

    /// Draws the object as it is at `t`, over an image with per-pixel noise `noise`.
    pub fn add_to(&self, sci: &mut [f32], w: usize, t: f64, psf_sigma: f64, noise: f64) {
        let h = sci.len() / w;
        let reach = (4.0 * psf_sigma).ceil() as isize;
        let s2 = psf_sigma * psf_sigma;
        let peak = noise * self.flux(psf_sigma) / (std::f64::consts::TAU * s2);
        let (cx, cy) = (self.x + self.vx * t, self.y + self.vy * t);
        for y in cy.round() as isize - reach..=cy.round() as isize + reach {
            for x in cx.round() as isize - reach..=cx.round() as isize + reach {
                if x >= 0 && y >= 0 && x < w as isize && y < h as isize {
                    let r2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                    sci[y as usize * w + x as usize] += (peak * (-r2 / (2.0 * s2)).exp()) as f32;
                }
            }
        }
    }

    /// Within 3 px of the true track at both ends of the sequence.
    pub fn matches(&self, c: &Candidate, span: f64) -> bool {
        [-span / 2.0, span / 2.0].iter().all(|t| {
            let dx = c.x as f64 + c.vx * t - self.x - self.vx * t;
            let dy = c.y as f64 + c.vy * t - self.y - self.vy * t;
            dx.hypot(dy) <= 3.0
        })
    }
}

/// `n` evenly spaced frames over `span` days, centred on the reference epoch.
// ponytail: ideal noise, no star residuals, no trailing within an exposure;
// real sequences are the test for those.
pub fn sequence(
    w: usize,
    h: usize,
    n: usize,
    span: f64,
    psf_sigma: f64,
    objects: &[Object],
    rng: &mut Rng,
) -> Vec<Frame> {
    assert!(n > 1, "need at least two frames");
    (0..n)
        .map(|i| {
            let t = span * (i as f64 / (n - 1) as f64 - 0.5);
            let mut sci: Vec<f32> = (0..w * h).map(|_| rng.normal() as f32).collect();
            for o in objects {
                o.add_to(&mut sci, w, t, psf_sigma, 1.0);
            }
            Frame { t, offset: (0.0, 0.0), sci, var: vec![1.0; w * h] }
        })
        .collect()
}
