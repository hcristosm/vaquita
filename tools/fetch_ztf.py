"""Downloads the public ZTF difference images and PSFs of one night, field and
quadrant from IRSA. Standard library only. Three connections, with pauses;
files already there are skipped, so it can be interrupted and resumed.

    python tools/fetch_ztf.py 2018-07-13 283 6 1 zr dados/20180713_283_c06_q1
"""
import csv
import datetime
import hashlib
import io
import os
import sys
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

IBE = "https://irsa.ipac.caltech.edu/ibe"
night, field, ccd, quadrant, band, out = sys.argv[1:]
day = datetime.date.fromisoformat(night)


def get(url):
    for attempt in range(6):
        try:
            with urllib.request.urlopen(url, timeout=120) as r:
                body, size = r.read(), r.headers.get("Content-Length")
            if size is None or len(body) == int(size):
                return body
            problem = "short read"
        except OSError as e:
            if getattr(e, "code", 0) == 404:
                raise
            problem = e
        print(f"  {problem}; waiting", flush=True)
        time.sleep(10 * 2**attempt)
    raise OSError(f"giving up on {url}")


jd = day.toordinal() + 1721424.5
where = f"field={field} AND ccdid={ccd} AND qid={quadrant} AND filtercode='{band}'"
where += f" AND obsjd>={jd} AND obsjd<{jd + 1}"
query = urllib.parse.urlencode({"WHERE": where, "COLUMNS": "filefracday,obsjd", "ct": "csv"})
rows = csv.DictReader(io.StringIO(get(f"{IBE}/search/ztf/products/sci?{query}").decode()))
exposures = sorted({r["filefracday"] for r in rows})
print(len(exposures), "exposures", flush=True)

os.makedirs(out, exist_ok=True)
log = os.path.join(out, "origem.tsv")


def fetch(e):
    base = f"ztf_{e}_{int(field):06d}_{band}_c{int(ccd):02d}_o_q{quadrant}_"
    for kind in ("diffimgpsf.fits", "scimrefdiffimg.fits.fz"):
        url = f"{IBE}/data/ztf/products/sci/{e[:4]}/{e[4:8]}/{e[8:]}/{base}{kind}"
        path = os.path.join(out, base + kind)
        if os.path.exists(path):
            continue
        body = get(url)
        if not body.startswith(b"SIMPLE"):
            raise ValueError(f"not a FITS file: {url}")
        with open(path + ".part", "wb") as f:
            f.write(body)
        now = datetime.datetime.now(datetime.timezone.utc).strftime("%FT%TZ")
        with open(log, "a") as f:
            f.write(f"{now}\t{hashlib.sha256(body).hexdigest()}\t{url}\n")
        os.replace(path + ".part", path)
        time.sleep(0.5)
    return e


with ThreadPoolExecutor(3) as pool:
    for n, e in enumerate(pool.map(fetch, exposures), 1):
        print(n, e, flush=True)
