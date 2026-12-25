//! Public ZTF data from IRSA. Network access goes through the system's `curl`,
//! which Linux, macOS and Windows 10+ already have.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const IBE: &str = "https://irsa.ipac.caltech.edu/ibe";
/// Few connections: the server already refuses some requests with these.
const CONNECTIONS: usize = 3;

/// Downloads a URL, retrying while the server is busy.
pub fn get(url: &str, query: &[(&str, String)]) -> Result<Vec<u8>, String> {
    let mut c = Command::new("curl");
    c.args(["-sS", "--fail", "--get", "--proto", "=https", "--max-time", "120"]);
    c.args(["--retry", "5", "--retry-delay", "15", "--retry-connrefused"]);
    for (k, v) in query {
        c.args(["--data-urlencode", &format!("{k}={v}")]);
    }
    let out = c.arg(url).output().map_err(|e| format!("could not run curl: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Julian date at 0h UT of a YYYY-MM-DD date (Fliegel & Van Flandern 1968).
fn julian(date: &str) -> Option<f64> {
    let mut p = date.split('-').map(|v| v.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    if p.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let a = (m - 14) / 12;
    let n = 1461 * (y + 4800 + a) / 4 + 367 * (m - 2 - 12 * a) / 12
        - 3 * ((y + 4900 + a) / 100) / 4
        + d
        - 32075;
    Some(n as f64 - 0.5)
}

pub struct Quadrant<'a> {
    pub night: &'a str,
    pub field: u32,
    pub ccd: u32,
    pub quadrant: u32,
    pub band: &'a str,
}

/// Downloads the difference image and PSF of every exposure of one night. Files
/// already there are skipped. `log.tsv` keeps the SHA-256 and URL of each file.
pub fn ztf(q: &Quadrant, dir: &Path, progress: impl Fn(usize, usize) + Sync) -> Result<(), String> {
    let jd = julian(q.night).ok_or("the night must be YYYY-MM-DD")?;
    if !["zg", "zr", "zi"].contains(&q.band) {
        return Err("the band must be zg, zr or zi".into());
    }
    let filter = format!(
        "field={} AND ccdid={} AND qid={} AND filtercode='{}' AND obsjd>={jd} AND obsjd<{}",
        q.field,
        q.ccd,
        q.quadrant,
        q.band,
        jd + 1.0
    );
    let query =
        [("WHERE", filter), ("COLUMNS", "filefracday,obsjd".into()), ("ct", "csv".to_string())];
    let table = get(&format!("{IBE}/search/ztf/products/sci"), &query)?;
    let table = String::from_utf8_lossy(&table);
    let mut lines = table.lines();
    let column = lines
        .next()
        .and_then(|h| h.split(',').position(|c| c == "filefracday"))
        .ok_or("unexpected answer from IRSA")?;
    let mut exposures: Vec<&str> = lines
        .filter_map(|l| l.split(',').nth(column))
        .filter(|e| e.len() == 14 && e.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    exposures.sort();
    exposures.dedup();
    if exposures.is_empty() {
        return Err("no exposures found".into());
    }

    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    fs::create_dir_all(dir).map_err(io)?;
    let log = fs::File::options().create(true).append(true).open(dir.join("log.tsv"));
    let log = Mutex::new(log.map_err(io)?);
    let one = |e: &str| -> Result<(), String> {
        let base = format!("ztf_{e}_{:06}_{}_c{:02}_o_q{}_", q.field, q.band, q.ccd, q.quadrant);
        for kind in ["diffimgpsf.fits", "scimrefdiffimg.fits.fz"] {
            let path = dir.join(format!("{base}{kind}"));
            if path.exists() {
                continue;
            }
            let folder = format!("{}/{}/{}", &e[..4], &e[4..8], &e[8..]);
            let url = format!("{IBE}/data/ztf/products/sci/{folder}/{base}{kind}");
            let body = get(&url, &[])?;
            if !body.starts_with(b"SIMPLE") {
                return Err(format!("{url}: not a FITS file"));
            }
            let hash: String = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
            let part = path.with_extension("part");
            fs::write(&part, &body).map_err(io)?;
            writeln!(log.lock().unwrap(), "{hash}\t{url}").map_err(io)?;
            // Only complete files ever get the final name.
            fs::rename(&part, &path).map_err(io)?;
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    };
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let failed = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..CONNECTIONS {
            s.spawn(|| {
                while let Some(e) = exposures.get(next.fetch_add(1, Ordering::Relaxed)) {
                    match one(e) {
                        Ok(()) => {
                            progress(done.fetch_add(1, Ordering::Relaxed) + 1, exposures.len())
                        }
                        Err(e) => failed.lock().unwrap().push(e),
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!("{} exposures missing, run again to resume\n{}", failed.len(), failed.join("\n")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn julian_dates() {
        assert_eq!(super::julian("2018-07-13"), Some(2_458_312.5));
        assert_eq!(super::julian("2000-01-01"), Some(2_451_544.5));
        assert_eq!(super::julian("2018-13-01"), None);
        assert_eq!(super::julian("x"), None);
    }
}
