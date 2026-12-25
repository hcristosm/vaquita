#[cfg(feature = "gui")]
mod gui;

use std::{process::exit, time::Instant};
use vaquita::fetch::Quadrant;
use vaquita::known::{Known, MATCH, Track, VAGUE, identify, skybot};
use vaquita::survey::{Detection, Options, Sequence};
use vaquita::synth::{Object, Rng, sequence};
use vaquita::{Candidate, Psf, Stack, velocity_grid};

const USAGE: &str = "\
vaquita search DIR [options]   search a sequence of ZTF difference images

  --vx A,B      velocity range, px/day    (600,950)
  --vy A,B      velocity range, px/day    (-350,400)
  --step S      grid step, px over the sequence (1)
  --min-lh L    detection threshold       (6.5)
  --area X0,Y0,X1,Y1   part of the image  (all)
  --out FILE    save candidates as CSV
  --gpu 0       search on the CPU even if there is a GPU
  --null 1      control run: shuffled images, everything found is false

vaquita fetch NIGHT FIELD CCD QUADRANT BAND DIR
                               download a ZTF sequence, e.g. 2018-07-13 283 6 1 zr data

vaquita match DIR CANDIDATES.csv [CONTROL.csv]
                               compare candidates with known asteroids (SkyBoT)

vaquita view DIR CANDIDATES.csv
                               open the viewer; if the file does not exist yet,
                               the search can be run there and is saved to it

vaquita synth [options]        search synthetic images and measure how well it works

  --size N      image side, px            (512)
  --frames N    exposures                 (32)
  --span D      sequence length, days     (0.0616, about 1.5 h)
  --vx A,B      velocity range, px/day    (300,900)
  --vy A,B      velocity range, px/day    (-250,250)
  --step S      grid step, px over span   (1)
  --psf S       PSF sigma, px             (0.85)
  --trials N    images per brightness     (10)
  --objects N   objects per image         (10)
  --seed N      random seed               (1)";

/// Candidates below this are not extracted.
const FLOOR: f32 = 5.0;
const THRESHOLDS: [f32; 6] = [5.0, 5.5, 6.0, 6.5, 7.0, 7.5];
const RADIUS: f64 = 5.0;

struct Args {
    size: usize,
    frames: usize,
    span: f64,
    vx: (f64, f64),
    vy: (f64, f64),
    step: f64,
    psf: f64,
    trials: usize,
    objects: usize,
    seed: u64,
}

fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}\n\n{USAGE}");
    exit(2)
}

fn parse<T: std::str::FromStr>(key: &str, s: &str) -> T {
    s.parse().unwrap_or_else(|_| fail(&format!("bad value for {key}: {s}")))
}

fn range(key: &str, s: &str) -> (f64, f64) {
    let (a, b) = s.split_once(',').unwrap_or_else(|| fail(&format!("{key} needs A,B")));
    (parse(key, a), parse(key, b))
}

fn args(mut it: impl Iterator<Item = String>) -> Args {
    let mut a = Args {
        size: 512,
        frames: 32,
        span: 0.0616,
        vx: (300.0, 900.0),
        vy: (-250.0, 250.0),
        step: 1.0,
        psf: 0.85,
        trials: 10,
        objects: 10,
        seed: 1,
    };
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| fail(&format!("{k} needs a value")));
        match k.as_str() {
            "--size" => a.size = parse(&k, &v),
            "--frames" => a.frames = parse(&k, &v),
            "--span" => a.span = parse(&k, &v),
            "--vx" => a.vx = range(&k, &v),
            "--vy" => a.vy = range(&k, &v),
            "--step" => a.step = parse(&k, &v),
            "--psf" => a.psf = parse(&k, &v),
            "--trials" => a.trials = parse(&k, &v),
            "--objects" => a.objects = parse(&k, &v),
            "--seed" => a.seed = parse(&k, &v),
            _ => fail(&format!("unknown option {k}")),
        }
    }
    let positive = |v: f64| v.is_finite() && v > 0.0;
    let ordered = |(lo, hi): (f64, f64)| lo.is_finite() && hi.is_finite() && lo <= hi;
    if a.size == 0 || a.frames < 2 || a.trials == 0 || a.objects == 0 {
        fail("--size, --trials and --objects must be at least 1, --frames at least 2");
    }
    if ![a.span, a.step, a.psf].into_iter().all(positive) || !ordered(a.vx) || !ordered(a.vy) {
        fail("--span, --step and --psf must be positive, ranges must be increasing");
    }
    a
}

fn main() {
    let mut it = std::env::args().skip(1);
    match it.next().as_deref() {
        Some("search") => search(it),
        Some("fetch") => done(fetch(&it.collect::<Vec<_>>())),
        Some("match") => done(compare(&it.collect::<Vec<_>>())),
        #[cfg(feature = "gui")]
        Some("view") => {
            let [dir, file] = &it.collect::<Vec<_>>()[..] else {
                fail("view needs a folder and a file")
            };
            done(gui::run(dir.into(), file.into()))
        }
        #[cfg(not(feature = "gui"))]
        Some("view") => fail("this build has no viewer"),
        Some("synth") => synth(args(it)),
        Some("-h" | "--help") => println!("{USAGE}"),
        Some("-V" | "--version") => println!("vaquita {}", env!("CARGO_PKG_VERSION")),
        _ => fail("expected a command"),
    }
}

fn search(mut it: impl Iterator<Item = String>) {
    let dir = it.next().unwrap_or_else(|| fail("search needs a folder"));
    let mut o = Options::default();
    let mut out = None;
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| fail(&format!("{k} needs a value")));
        match k.as_str() {
            "--vx" => o.vx = range(&k, &v),
            "--vy" => o.vy = range(&k, &v),
            "--step" => o.step = parse(&k, &v),
            "--min-lh" => o.min_lh = parse(&k, &v),
            "--gpu" => o.gpu = parse::<u8>(&k, &v) != 0,
            "--null" => o.null = parse::<u8>(&k, &v) != 0,
            "--out" => out = Some(v),
            "--area" => {
                let a: Vec<usize> = v.split(',').map(|n| parse(&k, n)).collect();
                o.area = Some(a.try_into().unwrap_or_else(|_| fail("--area needs X0,Y0,X1,Y1")));
            }
            _ => fail(&format!("unknown option {k}")),
        }
    }
    let ordered = |(lo, hi): (f64, f64)| lo.is_finite() && hi.is_finite() && lo <= hi;
    let positive = o.step.is_finite() && o.step > 0.0 && o.min_lh > 0.0;
    if !ordered(o.vx) || !ordered(o.vy) || !positive {
        fail("--step and --min-lh must be positive, ranges must be increasing");
    }
    done(report(dir.as_ref(), &o, out.as_deref()));
}

fn done(r: Result<(), String>) {
    if let Err(e) = r {
        eprintln!("error: {e}");
        exit(1)
    }
}

fn fetch(a: &[String]) -> Result<(), String> {
    let [night, field, ccd, quadrant, band, dir] = a else { fail("fetch needs six arguments") };
    let q = Quadrant {
        night,
        field: parse("FIELD", field),
        ccd: parse("CCD", ccd),
        quadrant: parse("QUADRANT", quadrant),
        band,
    };
    vaquita::fetch::ztf(&q, dir.as_ref(), |n, of| eprintln!("{n} of {of}"))
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
struct Row {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    track: Track,
    mag: f64,
    lh: f64,
    consistent: bool,
    /// LH in each third of the sequence.
    parts: [f64; 3],
}

impl From<&Detection> for Row {
    fn from(d: &Detection) -> Self {
        let c = d.found;
        Self {
            x: c.x as f64,
            y: c.y as f64,
            vx: c.vx,
            vy: c.vy,
            track: Track { ra: d.ra, dec: d.dec, rate: d.rate },
            mag: d.mag,
            lh: c.lh as f64,
            consistent: d.consistent(),
            parts: std::array::from_fn(|i| d.parts[i].lh as f64),
        }
    }
}

fn rows(path: impl AsRef<std::path::Path>) -> Result<Vec<Row>, String> {
    let path = path.as_ref().display();
    let text = std::fs::read_to_string(path.to_string()).map_err(|e| format!("{path}: {e}"))?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split(',').collect();
    let mut out = Vec::new();
    for l in lines {
        let f: Vec<&str> = l.split(',').collect();
        let text = |name: &str| {
            let i = head.iter().position(|h| *h == name);
            i.and_then(|i| f.get(i)).copied().ok_or(format!("{path}: missing column {name}"))
        };
        let num = |name: &str| text(name)?.parse::<f64>().map_err(|e| format!("{path}: {e}"));
        out.push(Row {
            x: num("x")?,
            y: num("y")?,
            vx: num("vx")?,
            vy: num("vy")?,
            track: Track {
                ra: num("ra")?,
                dec: num("dec")?,
                rate: (num("rate_ra")?, num("rate_dec")?),
            },
            mag: num("mag")?,
            lh: num("lh")?,
            consistent: text("consistent")? == "true",
            parts: [num("lh1")?, num("lh2")?, num("lh3")?],
        });
    }
    Ok(out)
}

fn compare(a: &[String]) -> Result<(), String> {
    let (dir, file, control) = match a {
        [d, f] => (d, f, None),
        [d, f, c] => (d, f, Some(c)),
        _ => fail("match needs a folder and a CSV file"),
    };
    let dir = std::path::Path::new(dir);
    let seq = Sequence::open(dir)?;
    let half = seq.half_span();
    let (ra, dec) = seq.centre();
    let all = skybot(ra, dec, seq.epoch(), 1.2, &dir.join("skybot_all.txt"))?;
    let cover = seq.coverage(&all.iter().map(|k| k.track).collect::<Vec<_>>())?;
    let found = rows(file)?;
    let score = |r: &Row, k: &Known| r.track.separation(&k.track, half);

    // Best candidate of each known object, consistent ones first.
    let sure: Vec<(&Known, f64, Option<&Row>)> = all
        .iter()
        .zip(cover)
        .filter_map(|(k, c)| Some((k, c?)))
        .filter(|(k, _)| k.error <= VAGUE)
        .map(|(k, c)| {
            let near = found.iter().filter(|r| score(r, k) <= MATCH + k.error);
            (
                k,
                c,
                near.max_by(|a, b| {
                    (a.consistent, a.lh).partial_cmp(&(b.consistent, b.lh)).unwrap()
                }),
            )
        })
        .collect();
    println!("known asteroids   V mag   in frame   with data   found   consistent");
    for (lo, hi) in [(0, 20), (20, 21), (21, 22), (22, 23), (23, 99)] {
        let bin: Vec<_> =
            sure.iter().filter(|s| (lo as f64..hi as f64).contains(&s.0.mag)).collect();
        let data: Vec<_> = bin.iter().filter(|s| s.1 > 0.7).collect();
        let hit = data.iter().filter(|s| s.2.is_some()).count();
        let good = data.iter().filter(|s| s.2.is_some_and(|r| r.consistent)).count();
        println!("{lo:>19}-{hi:<2} {:>11} {:>11} {hit:>7} {good:>12}", bin.len(), data.len());
    }
    for (k, c, _) in sure.iter().filter(|s| s.1 > 0.7 && s.0.mag < 23.0) {
        let hit = sure.iter().any(|s| std::ptr::eq(s.0, *k) && s.2.is_some_and(|r| r.consistent));
        if !hit {
            println!("missed: {} V {} coverage {:.0}%", k.name, k.mag, 100.0 * c);
        }
    }

    let good: Vec<&Row> = found.iter().filter(|r| r.consistent).collect();
    let named = |r: &Row| identify(&r.track, &all, half).0.is_some();
    let unknown: Vec<&&Row> = good.iter().filter(|r| !named(r)).collect();
    // Shuffling leaves light of bright objects along their own tracks.
    let bright: Vec<&&Row> = good.iter().filter(|r| r.lh >= 50.0).collect();
    let control = control.map(rows).transpose()?;
    let false_: Option<Vec<&Row>> = control.as_ref().map(|c| {
        let clean = |r: &&Row| bright.iter().all(|b| b.track.passes(&r.track, half) > 10.0);
        c.iter().filter(|r| r.consistent).filter(clean).collect()
    });
    println!("\nconsistent candidates   known   not identified   control (false)");
    for t in [5.5, 6.0, 6.5, 7.0, 8.0, 10.0, 15.0] {
        let u = unknown.iter().filter(|r| r.lh >= t).count();
        let k = good.iter().filter(|r| r.lh >= t).count() - u;
        let f = false_.as_ref().map(|f| f.iter().filter(|r| r.lh >= t).count().to_string());
        println!("LH >= {t:<16} {k:>6} {u:>16} {:>17}", f.unwrap_or("-".into()));
    }
    println!("\nnot identified, best first:");
    for r in unknown.iter().take(30) {
        let maybe = identify(&r.track, &all, half).1;
        let t = r.track;
        println!(
            "{:<13} RA {:.5} Dec {:.5}  {:+.2} {:+.2} arcsec/h  mag {:.2}  LH {:.1}  {}",
            format!("({}, {})", r.x, r.y),
            t.ra,
            t.dec,
            t.rate.0,
            t.rate.1,
            r.mag,
            r.lh,
            if maybe.is_empty() { String::new() } else { format!("maybe {}", maybe.join(", ")) }
        );
    }
    Ok(())
}

fn csv(found: &[Detection]) -> String {
    let mut csv = String::from("x,y,vx,vy,ra,dec,rate_ra,rate_dec,mag,lh,consistent");
    (1..=3).for_each(|i| csv += &format!(",t{i},dx{i},dy{i},lh{i},flux{i}"));
    for d in found {
        let c = d.found;
        csv += &format!(
            "\n{},{},{:.1},{:.1},{:.6},{:.6},{:.2},{:.2},{:.2},{:.2},{}",
            c.x,
            c.y,
            c.vx,
            c.vy,
            d.ra,
            d.dec,
            d.rate.0,
            d.rate.1,
            d.mag,
            c.lh,
            d.consistent()
        );
        for p in &d.parts {
            csv += &format!(",{:.5},{:.2},{:.2},{:.2},{:.1}", p.t, p.dx, p.dy, p.lh, p.flux);
        }
    }
    csv + "\n"
}

fn report(dir: &std::path::Path, o: &Options, out: Option<&str>) -> Result<(), String> {
    let start = Instant::now();
    let seq = Sequence::open(dir)?;
    let (n, v) = (seq.len(), seq.velocities(o).len());
    eprintln!("{n} exposures, {v} velocities, reference epoch JD {:.6}", seq.epoch());
    let found = seq.search(o, |a, b, _| {
        eprintln!("block {a} of {}, {:.0} s", b.len(), start.elapsed().as_secs_f64())
    })?;
    match out {
        Some(path) => std::fs::write(path, csv(&found)).map_err(|e| format!("{path}: {e}"))?,
        None => print!("{}", csv(&found)),
    }
    let good = found.iter().filter(|d| d.consistent()).count();
    eprintln!("{} candidates, {good} consistent in the three parts", found.len());
    Ok(())
}

fn synth(a: Args) {
    let psf = Psf::gaussian(a.psf);
    let grid = velocity_grid(a.vx, a.vy, a.span, a.step);
    let mut rng = Rng(a.seed);
    let mut seconds = 0.0;
    println!(
        "{0}x{0} px, {1} frames, {2} velocities, {3} images per row",
        a.size,
        a.frames,
        grid.len(),
        a.trials
    );

    let mut run = |objects: &[Object], rng: &mut Rng| -> Vec<Candidate> {
        let frames = sequence(a.size, a.size, a.frames, a.span, a.psf, objects, rng);
        let stack = Stack::new(a.size, a.size, &frames, &psf);
        let start = Instant::now();
        let raw = stack.search(&grid, FLOOR);
        seconds += start.elapsed().as_secs_f64();
        stack.declutter(&raw, RADIUS, FLOOR)
    };

    print!("\n{:<34}", "LH threshold");
    THRESHOLDS.iter().for_each(|t| print!("{t:>8.1}"));
    let mut false_pos = [0usize; THRESHOLDS.len()];
    let mut max = 0f32;
    for _ in 0..a.trials {
        let found = run(&[], &mut rng);
        max = found.iter().fold(max, |m, c| m.max(c.lh));
        for (n, t) in false_pos.iter_mut().zip(THRESHOLDS) {
            *n += found.iter().filter(|c| c.lh >= t).count();
        }
    }
    let per_image = |n: usize| n as f64 / a.trials as f64;
    print!("\n{:<34}", "noise only: false per image");
    false_pos.iter().for_each(|&n| print!("{:>8.2}", per_image(n)));
    println!("   max LH {max:.2}");

    let snrs = [0.8, 1.0, 1.2, 1.4, 1.6, 2.0];
    for snr in snrs {
        let (mut hits, mut extra) = ([0usize; THRESHOLDS.len()], [0usize; THRESHOLDS.len()]);
        for _ in 0..a.trials {
            let side = (0.0, a.size as f64 - 1.0);
            let objects: Vec<_> = (0..a.objects)
                .map(|_| Object {
                    x: rng.range(side),
                    y: rng.range(side),
                    vx: rng.range(a.vx),
                    vy: rng.range(a.vy),
                    snr,
                })
                .collect();
            let found = run(&objects, &mut rng);
            for (k, t) in THRESHOLDS.iter().enumerate() {
                let above = || found.iter().filter(|c| c.lh >= *t);
                let hit = |o: &&Object| above().any(|c| o.matches(c, a.span));
                hits[k] += objects.iter().filter(hit).count();
                extra[k] +=
                    above().filter(|c| !objects.iter().any(|o| o.matches(c, a.span))).count();
            }
        }
        let ideal = snr * (a.frames as f64).sqrt();
        print!("{:<34}", format!("SNR {snr:.1}/frame (ideal LH {ideal:.1}): found"));
        hits.iter().for_each(|&n| print!("{:>7.0}%", 100.0 * per_image(n) / a.objects as f64));
        print!("\n{:<34}", "    false per image");
        extra.iter().for_each(|&n| print!("{:>8.2}", per_image(n)));
        println!();
    }
    let searches = a.trials * (1 + snrs.len());
    let tested = (a.size * a.size * grid.len() * searches) as f64;
    println!(
        "\n{:.2} s per search, {:.0} million trajectories/s",
        seconds / searches as f64,
        tested / seconds / 1e6
    );
}
