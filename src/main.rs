use std::{process::exit, time::Instant};
use vaquita::survey::{Options, Sequence};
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
  --null 1      control run: shuffled images, everything found is false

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
        Some("synth") => synth(args(it)),
        Some("-h" | "--help") => println!("{USAGE}"),
        _ => fail("expected a command"),
    }
}

fn search(mut it: impl Iterator<Item = String>) {
    let dir = it.next().unwrap_or_else(|| fail("search needs a folder"));
    let mut o = Options {
        vx: (600.0, 950.0),
        vy: (-350.0, 400.0),
        step: 1.0,
        min_lh: 6.5,
        area: None,
        null: false,
    };
    let mut out = None;
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| fail(&format!("{k} needs a value")));
        match k.as_str() {
            "--vx" => o.vx = range(&k, &v),
            "--vy" => o.vy = range(&k, &v),
            "--step" => o.step = parse(&k, &v),
            "--min-lh" => o.min_lh = parse(&k, &v),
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
    if let Err(e) = report(dir.as_ref(), &o, out.as_deref()) {
        eprintln!("error: {e}");
        exit(1)
    }
}

fn report(dir: &std::path::Path, o: &Options, out: Option<&str>) -> Result<(), String> {
    let start = Instant::now();
    let seq = Sequence::open(dir)?;
    let (n, v) = (seq.len(), seq.velocities(o).len());
    eprintln!("{n} exposures, {v} velocities, reference epoch JD {:.6}", seq.epoch());
    let found = seq
        .search(o, |a, b| eprintln!("block {a} of {b}, {:.0} s", start.elapsed().as_secs_f64()))?;
    let mut csv = String::from("x,y,vx,vy,ra,dec,rate_ra,rate_dec,mag,lh,consistent");
    (1..=3).for_each(|i| csv += &format!(",t{i},dx{i},dy{i},lh{i},flux{i}"));
    for d in &found {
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
    csv.push('\n');
    match out {
        Some(path) => std::fs::write(path, csv).map_err(|e| format!("{path}: {e}"))?,
        None => print!("{csv}"),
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
