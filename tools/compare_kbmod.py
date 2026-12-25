"""Compares VAQUITA with astropy (reading) and KBMOD (psi/phi and search).

Run examples/dump.rs first. Needs numpy, astropy and KBMOD's compiled `search`
module (CPU build is enough):

    git clone --recursive https://github.com/dirac-institute/kbmod && cd kbmod
    git checkout 127d0abe5e5f2ff116892634f562d221dcd78ce2
    cmake -S . -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build

    python tools/compare_kbmod.py DIFF.fits.fz OUTDIR kbmod/build
"""
import sys
import time

import numpy as np
from astropy.io import fits

diff, out, build = sys.argv[1:]
sys.path.insert(0, build)
import search as kb


def load(name, *shape):
    return np.fromfile(f"{out}/{name}", "<f4").reshape(shape)


def report(name, ours, theirs, limit, relative=True):
    d = np.abs(ours - theirs) / (np.abs(theirs).max() if relative else 1)
    ok = d.max() <= limit
    print(f"{'ok  ' if ok else 'FAIL'} {name}: max difference {d.max():.2e}, {d.size} values")
    return ok


good = True
truth = fits.getdata(diff).astype("f4")
ours = load("image", *truth.shape)
same = np.array_equal(ours, truth, equal_nan=True)
good &= same or report("image", *(np.nan_to_num(x) for x in (ours, truth)), 1e-6)
print(f"image identical to astropy: {same}")

side = int(np.sqrt(np.fromfile(f"{out}/psf", "<f4").size))
psf = load("psf", side, side)


def compare_psi_phi(name, sci, var, psi, phi):
    """KBMOD rescales next to gaps and edges, VAQUITA sums what exists, so the
    two must agree only where the whole PSF has data."""
    var = np.where(np.isfinite(sci), var, np.nan).astype("f4")
    kpsi, kphi = kb.generate_psi(sci, var, psf, False), kb.generate_phi(var, psf, False)
    gap = np.pad(~np.isfinite(sci), side // 2, constant_values=True).cumsum(0).cumsum(1)
    gap = np.pad(gap, ((1, 0), (1, 0)))
    full = gap[side:, side:] - gap[:-side, side:] - gap[side:, :-side] + gap[:-side, :-side] == 0
    empty = np.array_equal(phi == 0, ~np.isfinite(kphi))
    print(f"{name}: {full.mean():.1%} of pixels with full PSF; same empty pixels: {empty}")
    return (
        empty
        & report(f"{name} psi", psi[full], kpsi[full], 1e-5)
        & report(f"{name} phi", phi[full], kphi[full], 1e-5)
    )


big = [load(f"big_{k}", 1024, 1024) for k in ("sci", "var", "psi", "phi")]
good &= bool(compare_psi_phi("real 1024 px cutout", *big))

times = np.loadtxt(f"{out}/times")
grid = np.loadtxt(f"{out}/grid")
n = int(np.sqrt(np.fromfile(f"{out}/seq_lh", "<f4").size))
psi, phi = load("seq_psi", len(times), n, n), load("seq_phi", len(times), n, n)
# Same psi/phi on both sides, so this isolates the search. NaN is KBMOD's "no data".
psi, phi = (np.where(phi > 0, a, np.nan).astype("f4") for a in (psi, phi))
array = kb.PsiPhiArray()
kb.fill_psi_phi_array(array, 4, list(psi), list(phi), list(times))
params = kb.SearchParameters()
params.x_start_min = params.y_start_min = 0
params.x_start_max = params.y_start_max = n
params.results_per_pixel = 1
todo = kb.TrajectoryList([kb.Trajectory(vx=vx, vy=vy) for vx, vy in grid])
results = kb.TrajectoryList(1)
start = time.time()
kb.search_cpu_only(array, params, todo, results)
print(f"KBMOD search: {n * n * len(grid) / (time.time() - start) / 1e6:.1f} million trajectories/s")
lh = np.zeros((n, n), "f4")
for t in results.get_batch(0, n * n):
    lh[t.y, t.x] = max(t.lh, 0)
ours = load("seq_lh", n, n)
good &= bool(report("best LH per pixel", ours, np.where(lh >= 1e-6, lh, 0), 1e-3, relative=False))
sys.exit(not good)
