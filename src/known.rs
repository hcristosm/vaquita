//! Known asteroids, from the SkyBoT service of IMCCE.

use crate::fetch;
use std::path::Path;

/// Something moving in a straight line: position in degrees at the reference
/// epoch, motion in arcsec/h (the first one times cos(dec)).
#[derive(Clone, Copy, Debug)]
pub struct Track {
    pub ra: f64,
    pub dec: f64,
    pub rate: (f64, f64),
}

impl Track {
    /// Largest separation in arcsec within `half` hours of the epoch.
    pub fn separation(&self, o: &Track, half: f64) -> f64 {
        let turn = (self.ra - o.ra + 540.0).rem_euclid(360.0) - 180.0;
        let x = turn * o.dec.to_radians().cos() * 3600.0;
        let y = (self.dec - o.dec) * 3600.0;
        let (vx, vy) = (self.rate.0 - o.rate.0, self.rate.1 - o.rate.1);
        // The separation is a convex function of time: the largest is at an end.
        [-half, half].map(|t| (x + vx * t).hypot(y + vy * t)).into_iter().fold(0.0, f64::max)
    }

    /// Smallest distance in arcsec between the two paths on the sky, whatever the
    /// time each one is at a given place.
    pub fn passes(&self, o: &Track, half: f64) -> f64 {
        let at = |s: &Track, t: f64| Track {
            ra: s.ra + s.rate.0 * t / 3600.0 / s.dec.to_radians().cos(),
            dec: s.dec + s.rate.1 * t / 3600.0,
            rate: (0.0, 0.0),
        };
        let steps = || (-20..=20).map(|i| half * i as f64 / 20.0);
        steps()
            .flat_map(|a| steps().map(move |b| (a, b)))
            .map(|(a, b)| at(self, a).separation(&at(o, b), 0.0))
            .fold(f64::MAX, f64::min)
    }
}

pub struct Known {
    pub name: String,
    pub track: Track,
    pub mag: f64,
    /// Ephemeris uncertainty, arcsec.
    pub error: f64,
}

/// A match stays within this many arcsec, plus the ephemeris uncertainty, during
/// the whole sequence.
pub const MATCH: f64 = 3.0;
/// Known objects with a worse ephemeris (arcsec) would match almost anything;
/// they are only suggested, when the motion agrees too.
pub const VAGUE: f64 = 10.0;

/// The known object on this track, if any, and those with a poor ephemeris that
/// could be it. `half` is half the length of the sequence, hours.
pub fn identify<'a>(t: &Track, all: &'a [Known], half: f64) -> (Option<&'a Known>, Vec<&'a str>) {
    let off = |k: &Known| t.separation(&k.track, half);
    let sure = all.iter().filter(|k| k.error <= VAGUE && off(k) <= MATCH + k.error);
    let alike = |k: &Known| (t.rate.0 - k.track.rate.0).hypot(t.rate.1 - k.track.rate.1) < 1.5;
    let maybe = all.iter().filter(|k| k.error > VAGUE && off(k) <= k.error && alike(k));
    (sure.min_by(|a, b| off(a).total_cmp(&off(b))), maybe.map(|k| k.name.as_str()).collect())
}

/// Everything within a `side` degree box, seen from Palomar. The answer is kept
/// in `cache`, so it is asked only once.
pub fn skybot(ra: f64, dec: f64, jd: f64, side: f64, cache: &Path) -> Result<Vec<Known>, String> {
    let text = match std::fs::read_to_string(cache) {
        Ok(t) => t,
        Err(_) => {
            let query = [
                ("-ra", ra.to_string()),
                ("-dec", dec.to_string()),
                ("-ep", jd.to_string()),
                ("-bd", format!("{side}x{side}")),
                ("-mime", "text".into()),
                ("-output", "basic".into()),
                ("-observer", "I41".into()),
                ("-filter", "0".into()),
                ("-objFilter", "100".into()),
                ("-from", "vaquita".into()),
            ];
            let url = "https://ssp.imcce.fr/webservices/skybot/api/conesearch.php";
            let t = String::from_utf8_lossy(&fetch::get(url, &query)?).into_owned();
            if !t.starts_with("# Flag: 1") {
                return Err(format!("SkyBoT: {}", t.lines().next().unwrap_or("empty answer")));
            }
            std::fs::write(cache, &t).map_err(|e| format!("{}: {e}", cache.display()))?;
            t
        }
    };
    text.lines()
        .filter(|l| !l.starts_with('#') && l.contains('|'))
        .map(|l| parse(l).ok_or(format!("unexpected SkyBoT line: {l}")))
        .collect()
}

/// Num | Name | RA(h) | DE(deg) | Class | Mv | Err | d | dRA | dDEC | ...
fn parse(line: &str) -> Option<Known> {
    let f: Vec<&str> = line.split('|').map(str::trim).collect();
    let sexagesimal = |s: &str| {
        let v: Option<Vec<f64>> = s.split_whitespace().map(|p| p.parse().ok()).collect();
        let [a, b, c] = v?[..] else { return None };
        let value = a.abs() + b / 60.0 + c / 3600.0;
        Some(if s.starts_with('-') { -value } else { value })
    };
    let number = |i: usize| f.get(i)?.parse::<f64>().ok();
    Some(Known {
        name: f.get(1)?.to_string(),
        track: Track {
            ra: 15.0 * sexagesimal(f.get(2)?)?,
            dec: sexagesimal(f.get(3)?)?,
            rate: (number(8)?, number(9)?),
        },
        mag: number(5)?,
        error: number(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skybot_line_and_separation() {
        let l = " - | 2018 NE4 | 18 44 30.7661 | -00 45 1.193 | NEA>Amor | 18.9 | 1.820 | 634.5 | -35.6034 | 94.874 | 0.3 | 1.3 ";
        let k = parse(l).unwrap();
        assert!((k.track.ra - 281.128192).abs() < 1e-6, "{}", k.track.ra);
        assert!((k.track.dec + 0.750331).abs() < 1e-6, "sign of -00: {}", k.track.dec);
        let near = Track { dec: k.track.dec + 1.0 / 3600.0, rate: (-35.6034, 95.874), ..k.track };
        assert!((near.separation(&k.track, 2.0) - 3.0).abs() < 1e-6);
        assert!(parse("a | b").is_none());
    }
}
