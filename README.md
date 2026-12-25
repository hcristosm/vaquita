# VAQUITA

**Vendor-Agnostic QUick Image Tracker for Asteroids.** [Leia em português](README.pt-BR.md)

VAQUITA looks for asteroids too faint to be seen in any single image. It tests many possible trajectories, shifts a sequence of images along each one and adds them up. Something that was lost in the noise of every exposure shows up in the sum. The technique is known as shift-and-stack or synthetic tracking.

![One exposure on the left, with nothing that stands out from the noise at the centre; on the right, 133 exposures added along the motion of the asteroid, which shows up as a clear dot](docs/sum.png)

*2015 XW142, magnitude 21.7: one 30 s exposure, and 133 of them added along its motion. Data: ZTF.*

It reports **candidates for review, never discoveries**, and it does not send anything to the Minor Planet Center.

> Early development. It reads ZTF difference images and searches on the GPU, of any vendor, or on the CPU.

## Does it work?

Test on a real sequence: 133 ZTF exposures of 30 s taken on 2018-07-13 (field 283, CCD 6, quadrant 1). A single exposure reaches about magnitude 20.4. Known asteroids with a good orbit that lie on usable pixels:

| V magnitude | Known | Recovered in all three thirds of the sequence |
|---|---|---|
| up to 20 | 14 | 12, plus 2018 NE4 in a separate fast-motion search |
| 20 to 21 | 8 | 8 |
| 21 to 22 | 22 | 21 |
| 22 to 23 | 6 | 5 |
| beyond 23 | 3 | 0 |

At LH 10 or more, 25 further candidates matched no known asteroid with a good orbit. A control run with the images shuffled in time gave 4 false ones at the same level, after removing the light that very bright objects leave behind. These candidates have not been checked with the Minor Planet Center.

The search gives the same likelihood as [KBMOD](https://github.com/dirac-institute/kbmod) for the same input, pixel by pixel (`tools/compare_kbmod.py`).

## Install

Packages for Linux and Windows (64-bit) are in [Releases](https://github.com/hcristosm/vaquita/releases). Unpack one and run `vaquita` from a terminal in that folder: `./vaquita --help` on Linux, `.\vaquita --help` on Windows. The programs are not signed, so Windows may show a warning the first time. Downloading data needs `curl`, already present on Linux, macOS and Windows 10 or later.

To build it yourself, you need [Rust](https://rustup.rs).

```
git clone https://github.com/hcristosm/vaquita
cd vaquita
cargo build --release
```

The program is `target/release/vaquita`. Linux and Windows are tested automatically.

## Use

```
vaquita synth                                         # self-test on synthetic images
vaquita fetch 2018-07-13 283 6 1 zr data              # about 1 GB from IRSA
vaquita search data --min-lh 5.5 --out found.csv      # about 11 min on the CPU of an 8-thread laptop
vaquita search data --min-lh 5.5 --null 1 --out control.csv
vaquita match data found.csv control.csv              # compare with SkyBoT
vaquita view data found.csv                           # look at the candidates
```

![The viewer: map of the sky and list of candidates, image of the field with the asteroids marked, and cutouts of the selected one](docs/viewer.jpg)

*The validation sequence in the viewer, with the known asteroids shown. Data: ZTF.*

`vaquita view` opens a window with the image, the position in the sky and the candidates with LH of 10 or more. For each one it shows a single exposure next to the growing sum, and the three parts of the sequence. Your verdicts are saved next to the CSV file. If the file does not exist yet, you can run the search in the window and watch it advance. The window is in English or Portuguese, with a button to switch. On machines without a screen, build with `--no-default-features`. The window needs a graphics driver with OpenGL 2.0 or later; the other commands do not.

The search uses the GPU when there is one (Vulkan, DirectX 12 or Metal) and the CPU otherwise. The GPU only chooses the best trajectory of each pixel; the final numbers always come from the CPU. `--gpu 0` turns it off, and the variable `VAQUITA_GPU` picks one by part of its name.

`vaquita --help` lists the options. The default velocity range suits main-belt asteroids in that field; other fields need their own `--vx` and `--vy`.

## How it works

1. Reads the difference images and estimates their noise.
2. Correlates each one with its PSF to obtain the psi and phi images of Whidden et al. (2019).
3. At each sky position, removes what stays constant through the sequence and gives less weight to stars that subtract badly.
4. Sums psi and phi along every trajectory. Pointing offsets are part of the trajectory, so images are never resampled.
5. Merges the trajectories that touch the same object.
6. Measures each candidate again in three parts of the sequence that share no image. A real object must appear in all three, where predicted and equally bright.

## Credits and license

Written by Mateus Hcristos Leptokarydis. Sources are in [REFERENCES.md](REFERENCES.md); to cite VAQUITA, use DOI [10.5281/zenodo.25642850](https://doi.org/10.5281/zenodo.25642850), which always leads to the latest version, or the DOI of the version you used, listed there. See also [CITATION.cff](CITATION.cff).

Licensed under the [GNU AGPL v3 or later](LICENSE).
