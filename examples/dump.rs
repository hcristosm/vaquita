//! Writes what tools/compare_kbmod.py needs: VAQUITA's reading of a real
//! difference image, its psi/phi, and a search over a sequence made of cutouts
//! of that image (real noise, residuals and gaps) with one object added.
//!
//! cargo run --release --example dump -- DIFF.fits.fz PSF.fits OUTDIR

use std::{fs, path::Path};
use vaquita::synth::Object;
use vaquita::{Frame, Psf, Stack, fits, prep, velocity_grid};

fn save<'a>(dir: &Path, name: &str, images: impl IntoIterator<Item = &'a Vec<f32>>) {
    let bytes: Vec<u8> = images.into_iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    fs::write(dir.join(name), bytes).unwrap();
}

fn cut(data: &[f32], w: usize, x0: usize, y0: usize, n: usize) -> Vec<f32> {
    (y0..y0 + n).flat_map(|y| data[y * w + x0..y * w + x0 + n].iter().copied()).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, diff, psf, out] = &a[..] else { panic!("usage: dump DIFF PSF OUTDIR") };
    let out = Path::new(out);
    fs::create_dir_all(out).unwrap();
    let image = fits::read(diff).unwrap();
    let psf = Psf::from_image(&fits::read(psf).unwrap()).unwrap();
    save(out, "image", [&image.data]);
    save(out, "psf", [&psf.data]);
    let (m, s) = prep::median_sigma(image.data.iter().copied()).unwrap();
    let sci: Vec<f32> = image.data.iter().map(|v| v - m).collect();
    let whole = Frame { t: 0.0, offset: (0.0, 0.0), var: vec![s * s; sci.len()], sci };
    println!("noise {:.3}", whole.var[0].sqrt());

    // One 1024 px cutout for psi/phi.
    let one = |f: &Frame, x, y, n, t| Frame {
        t,
        offset: (0.0, 0.0),
        sci: cut(&f.sci, image.w, x, y, n),
        var: cut(&f.var, image.w, x, y, n),
    };
    let big = [one(&whole, 1600, 1000, 1024, 0.0)];
    let s = Stack::new(1024, 1024, &big, &psf);
    save(out, "big_sci", [&big[0].sci]);
    save(out, "big_var", [&big[0].var]);
    save(out, "big_psi", &s.psi);
    save(out, "big_phi", &s.phi);

    // Twelve 200 px cutouts as if they were one sequence.
    let n = 200;
    let o = Object { x: 60.3, y: 80.6, vx: 1500.0, vy: -700.0, snr: 4.0 };
    let frames: Vec<Frame> = (0..12)
        .map(|i| {
            // Not a round step: shifts of exactly half a pixel are a coin toss
            // between any two implementations.
            let t = i as f64 * 0.004_987_3;
            let mut f = one(&whole, 100 + 240 * (i % 6), 300 + 1500 * (i / 6), n, t);
            let noise = f.var[0].sqrt() as f64;
            o.add_to(&mut f.sci, n, t, 0.85, noise);
            f
        })
        .collect();
    let s = Stack::new(n, n, &frames, &psf);
    // KBMOD stores velocities as f32, so use the same values.
    let grid: Vec<_> = velocity_grid((1000.0, 2000.0), (-1200.0, -200.0), 0.055, 2.0)
        .into_iter()
        .map(|(vx, vy)| (vx as f32 as f64, vy as f32 as f64))
        .collect();
    let found = s.search(&grid, 1e-6);
    println!("{} velocities, best {:?}", grid.len(), found[0]);
    save(out, "seq_sci", frames.iter().map(|f| &f.sci));
    save(out, "seq_var", frames.iter().map(|f| &f.var));
    save(out, "seq_psi", &s.psi);
    save(out, "seq_phi", &s.phi);
    let mut lh = vec![0f32; n * n];
    found.iter().for_each(|c| lh[c.y * n + c.x] = c.lh);
    save(out, "seq_lh", [&lh]);
    let list = |v: Vec<String>| v.join("\n");
    fs::write(out.join("times"), list(s.t.iter().map(f64::to_string).collect())).unwrap();
    fs::write(out.join("grid"), list(grid.iter().map(|v| format!("{} {}", v.0, v.1)).collect()))
        .unwrap();
}
