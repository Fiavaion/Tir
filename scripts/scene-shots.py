#!/usr/bin/env python3
"""scene-shots.py [--res 505] [--out DIR] [--tile 800] [--cols 2] [slug ...]
Builds scenes/<slug>.tir from scenes/specs/<slug>.json, renders each with `tir snapshot`
using the spec's camera, and tiles the renders into DIR/sheet.png. Needs target/release/tir."""
import argparse, json, os, subprocess, sys
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ap = argparse.ArgumentParser()
ap.add_argument("--res", type=int, default=505)
ap.add_argument("--out", default=os.path.join(root, "target", "shots"))
ap.add_argument("--tile", type=int, default=800)
ap.add_argument("--cols", type=int, default=2)
ap.add_argument("--sheet", default="sheet.png")
ap.add_argument("slugs", nargs="*")
a = ap.parse_args()
specs = os.path.join(root, "scenes", "specs")
slugs = a.slugs or sorted(f[:-5] for f in os.listdir(specs) if f.endswith(".json"))
os.makedirs(a.out, exist_ok=True)
tir = os.path.join(root, "target", "release", "tir")
pngs = []
for slug in slugs:
    spec_path = os.path.join(specs, f"{slug}.json")
    spec = json.load(open(spec_path))
    proj = os.path.join(root, "scenes", f"{slug}.tir")
    subprocess.run([sys.executable, os.path.join(root, "scripts", "mkscene.py"), spec_path, proj], check=True, capture_output=True)
    cam = spec.get("camera", {})
    png = os.path.join(a.out, f"{slug}.png")
    cmd = [tir, "snapshot", proj, "--out", png, "--res", str(a.res),
           "--pitch", str(cam.get("pitch", 24)), "--yaw", str(cam.get("yaw", 40)),
           "--distance", str(cam.get("distance", 0.9))]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        print(f"{slug}: FAILED\n{r.stderr.strip()}")
        continue
    print(f"{slug}: ok")
    pngs.append(png)
if pngs:
    subprocess.run([tir, "contact", "--out", os.path.join(a.out, a.sheet), "--tile", str(a.tile), "--columns", str(a.cols)] + pngs, check=True)
