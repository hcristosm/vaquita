"""Compares candidates from `vaquita search` with the asteroids SkyBoT places in
the reference image. Needs numpy and astropy.

    python tools/match_known.py DIR CANDIDATES.csv [CONTROL.csv]

A match is within 3 arcsec, plus the ephemeris uncertainty, at BOTH ends of the
sequence. This was fixed before looking at any result.
"""
import csv
import glob
import os
import sys
import urllib.parse
import urllib.request

import numpy as np
from astropy.io import fits
from astropy.wcs import WCS

folder, *files = sys.argv[1:]
LIMIT = 3.0
BINS = [0, 19, 20, 21, 22, 23, 30]

paths = sorted(glob.glob(f"{folder}/*scimrefdiffimg.fits.fz"))
ref = paths[len(paths) // 2]
header = fits.getheader(ref, 1)
image = fits.getdata(ref)
wcs = WCS(header)
jd = header["OBSJD"] + header["EXPTIME"] / 2 / 86400
half = (fits.getheader(paths[-1], 1)["OBSJD"] - fits.getheader(paths[0], 1)["OBSJD"]) * 12  # h

cache = f"{folder}/skybot.txt"
if not os.path.exists(cache):
    ra, dec = wcs.all_pix2world(image.shape[1] / 2, image.shape[0] / 2, 0)
    query = {"-ra": ra, "-dec": dec, "-ep": jd, "-bd": "1.0x1.0", "-mime": "text", "-output": "basic",
             "-observer": "I41", "-filter": 120, "-objFilter": 100, "-from": "vaquita"}
    url = "https://ssp.imcce.fr/webservices/skybot/api/conesearch.php?" + urllib.parse.urlencode(query)
    with urllib.request.urlopen(url, timeout=120) as r:
        text = r.read().decode()
    if not text.startswith("# Flag: 1"):
        sys.exit(f"SkyBoT failed: {text[:200]}")
    open(cache, "w").write(text)

known = []
for line in open(cache):
    if line.startswith("#") or "|" not in line:
        continue
    f = [v.strip() for v in line.split("|")]
    sexa = lambda s: [float(v) for v in s.split()]
    h, m, s = sexa(f[2])
    d, dm, ds = sexa(f[3])
    sign = -1 if f[3].startswith("-") else 1
    k = dict(name=f[1], ra=15 * (h + m / 60 + s / 3600), dec=sign * (abs(d) + dm / 60 + ds / 3600),
             mag=float(f[5]), err=float(f[6]), rate=(float(f[8]), float(f[9])))
    k["x"], k["y"] = (float(v) for v in wcs.all_world2pix(k["ra"], k["dec"], 0))
    x, y = round(k["x"]), round(k["y"])
    if 0 <= x < image.shape[1] and 0 <= y < image.shape[0]:
        # Share of the track, in the reference image, that has data.
        t = np.linspace(-half, half, 50)
        px = np.clip(np.round(x - k["rate"][0] * t / 1.0125).astype(int), 0, image.shape[1] - 1)
        py = np.clip(np.round(y - k["rate"][1] * t / 1.0125).astype(int), 0, image.shape[0] - 1)
        k["seen"] = np.isfinite(image[py, px]).mean()
        known.append(k)


def distance(c, k):
    cosd = np.cos(np.radians(k["dec"]))
    dx = (float(c["ra"]) - k["ra"]) * cosd * 3600
    dy = (float(c["dec"]) - k["dec"]) * 3600
    vx, vy = float(c["rate_ra"]) - k["rate"][0], float(c["rate_dec"]) - k["rate"][1]
    return max(np.hypot(dx + vx * t, dy + vy * t) for t in (-half, half)) - k["err"]


def match(path):
    rows = list(csv.DictReader(open(path)))
    pairs = {}
    for i, k in enumerate(known):
        near = [c for c in rows if distance(c, k) <= LIMIT]
        if near:
            pairs[i] = max(near, key=lambda c: float(c["lh"]))
    taken = {id(c) for c in pairs.values()}
    return rows, pairs, [c for c in rows if id(c) not in taken]


for path in files:
    rows, pairs, rest = match(path)
    ok = lambda c: c["consistent"] == "true"
    print(f"\n{path}: {len(rows)} candidates, {sum(map(ok, rows))} consistent in three parts")
    print(f"matched {len(pairs)} known; unmatched {len(rest)}, of which {sum(map(ok, rest))} consistent")
    print("V mag     known  with data  found  consistent")
    for a, b in zip(BINS, BINS[1:]):
        i = [i for i, k in enumerate(known) if a <= k["mag"] < b]
        data = [j for j in i if known[j]["seen"] > 0.7]
        hit = [j for j in i if j in pairs]
        print(f"{a:2}-{b:2} {len(i):9} {len(data):10} {len(hit):6} {sum(ok(pairs[j]) for j in hit):11}")
    if path == files[0]:
        print("\nname                 V  seen    lh   mag  consistent  miss(\")  err(\")  lh1  lh2  lh3")
        for i, k in sorted(enumerate(known), key=lambda p: p[1]["mag"]):
            line = f"{k['name']:18} {k['mag']:4.1f}  {k['seen']:3.0%}"
            if c := pairs.get(i):
                line += (f" {float(c['lh']):6.1f} {c['mag']:>5}  {c['consistent']:>5}  "
                         f"{distance(c, k) + k['err']:7.2f} {k['err']:7.2f}  {c['lh1']:>5} {c['lh2']:>5} {c['lh3']:>5}")
            print(line)
        print("\nbrightest unmatched, consistent:")
        for c in [c for c in rest if ok(c)][:15]:
            print({k: c[k] for k in ("x", "y", "rate_ra", "rate_dec", "mag", "lh", "lh1", "lh2", "lh3")})
