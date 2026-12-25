//! Pixel to sky and back for TPV headers (tangent plane plus polynomial), the
//! convention ZTF uses: https://fits.gsfc.nasa.gov/registry/tpvwcs/tpv.html
//! Pixels count from 0, angles are in degrees.
// ponytail: terms up to 4th order, as in ZTF; higher ones are reported as errors.

use crate::fits::Header;

pub struct Wcs {
    crpix: [f64; 2],
    crval: [f64; 2],
    cd: [[f64; 2]; 2],
    pv: [[f64; 17]; 2],
}

impl Wcs {
    pub fn new(h: &Header) -> Result<Self, String> {
        if h.text("CTYPE1") != Some("RA---TPV") || h.text("CTYPE2") != Some("DEC--TPV") {
            return Err("only TPV coordinates are supported".into());
        }
        let mut pv = [[0.0; 17]; 2];
        for (a, terms) in pv.iter_mut().enumerate() {
            terms[1] = 1.0;
            for k in 0..40 {
                let key = format!("PV{}_{k}", a + 1);
                if h.text(&key).is_some() {
                    *terms.get_mut(k).ok_or(format!("{key} not supported"))? = h.get(&key)?;
                }
            }
        }
        Ok(Self {
            crpix: [h.get("CRPIX1")?, h.get("CRPIX2")?],
            crval: [h.get("CRVAL1")?, h.get("CRVAL2")?],
            cd: [[h.get("CD1_1")?, h.get("CD1_2")?], [h.get("CD2_1")?, h.get("CD2_2")?]],
            pv,
        })
    }

    pub fn to_sky(&self, x: f64, y: f64) -> (f64, f64) {
        let (u, v) = (x + 1.0 - self.crpix[0], y + 1.0 - self.crpix[1]);
        let a = self.cd[0][0] * u + self.cd[0][1] * v;
        let b = self.cd[1][0] * u + self.cd[1][1] * v;
        // The second axis uses the same polynomial with the axes swapped.
        let xi = poly(&self.pv[0], a, b).to_radians();
        let eta = poly(&self.pv[1], b, a).to_radians();
        let (sin0, cos0) = self.crval[1].to_radians().sin_cos();
        let den = cos0 - eta * sin0;
        let ra = self.crval[0] + xi.atan2(den).to_degrees();
        let dec = (sin0 + eta * cos0).atan2(xi.hypot(den)).to_degrees();
        (ra.rem_euclid(360.0), dec)
    }

    /// Newton iteration on `to_sky`, starting from the image centre. For
    /// positions in or near the image.
    pub fn to_pixel(&self, ra: f64, dec: f64) -> (f64, f64) {
        let cosd = dec.to_radians().cos();
        let miss = |x, y| {
            let (r, d) = self.to_sky(x, y);
            (((r - ra + 540.0).rem_euclid(360.0) - 180.0) * cosd, d - dec)
        };
        let (mut x, mut y) = (self.crpix[0], self.crpix[1]);
        for _ in 0..8 {
            let (e, n) = miss(x, y);
            let ((ex, nx), (ey, ny)) = (miss(x + 1.0, y), miss(x, y + 1.0));
            let (a, b, c, d) = (ex - e, ey - e, nx - n, ny - n);
            let det = a * d - b * c;
            x -= (d * e - b * n) / det;
            y -= (a * n - c * e) / det;
        }
        (x, y)
    }
}

fn poly(p: &[f64; 17], x: f64, y: f64) -> f64 {
    let r = x.hypot(y);
    p[0] + p[1] * x
        + p[2] * y
        + p[3] * r
        + p[4] * x * x
        + p[5] * x * y
        + p[6] * y * y
        + p[7] * x.powi(3)
        + p[8] * x * x * y
        + p[9] * x * y * y
        + p[10] * y.powi(3)
        + p[11] * r.powi(3)
        + p[12] * x.powi(4)
        + p[13] * x.powi(3) * y
        + p[14] * x * x * y * y
        + p[15] * x * y.powi(3)
        + p[16] * y.powi(4)
}

/// Angle between two (ra, dec) positions, all in degrees.
pub fn separation(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (d1, d2, r) = (a.1.to_radians(), b.1.to_radians(), (b.0 - a.0).to_radians());
    let h = ((d2 - d1) / 2.0).sin().powi(2) + d1.cos() * d2.cos() * (r / 2.0).sin().powi(2);
    2.0 * h.sqrt().min(1.0).asin().to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agrees_with_astropy_on_a_ztf_header() {
        // Pose 20180713292998, CCD 6, quadrant 1.
        let mut pv = [[0.0; 17]; 2];
        pv[0] = [
            5.708246234895e-06,
            0.9998652383132,
            3.479952506784e-05,
            0.0,
            -0.0003305206450254,
            -0.0002799803769256,
            -0.0001173477215293,
            -3.022926118211e-05,
            -0.0002054039085294,
            -8.062169086286e-05,
            4.740717379552e-05,
            0.0,
            -0.0003139801602893,
            5.866938069782e-05,
            0.000206480858196,
            0.0001007482031489,
            0.0003749477369722,
        ];
        pv[1] = [
            5.218071237312e-06,
            1.000211341389,
            3.466176406666e-05,
            0.0,
            -0.0006226012518794,
            -0.0003990173829173,
            -6.374822888914e-05,
            3.529429743236e-05,
            -0.0001593061180604,
            1.172534267051e-05,
            -6.463417146562e-05,
            0.0,
            0.0005508819747774,
            0.0002926260384229,
            -0.0001287894926639,
            0.0001633980559344,
            -0.0001980023817898,
        ];
        let w = Wcs {
            crpix: [1536.5, 1540.5],
            crval: [281.3222489808, -24.75283939805],
            cd: [
                [-0.0002812973445717, 2.764145900391e-06],
                [-2.679104883789e-06, -0.0002813479965624],
            ],
            pv,
        };
        for (x, y, ra, dec) in [
            (0.0, 0.0, 281.791338993334, -24.314960317392),
            (1535.5, 1539.5, 281.322255266567, -24.752834179979),
            (3071.0, 3079.0, 280.849594820557, -25.189597104674),
            (100.0, 2900.0, 281.772314060286, -25.131205618165),
        ] {
            let (r, d) = w.to_sky(x, y);
            assert!((r - ra).abs() < 1e-8 && (d - dec).abs() < 1e-8, "{r} {d} vs {ra} {dec}");
            let (px, py) = w.to_pixel(ra, dec);
            assert!((px - x).hypot(py - y) < 1e-3, "{px} {py} vs {x} {y}");
        }
    }
}
