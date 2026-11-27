#!/usr/bin/env python3
"""scene-shots.py [--res 505] [--out DIR] [--tile 800] [--cols 2] [slug ...]
Builds scenes/<slug>.tir from scenes/specs/<slug>.json, renders each with `tir snapshot`
using the spec's camera, and tiles the renders into DIR/sheet.png. Needs target/release/tir
(tir.exe on Windows). Exits 1 when any scene fails."""
import argparse
import json
import os
import subprocess
import sys

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def run(cmd):
    """Run `cmd`; returns (ok, stderr text). A missing program is a failure with a message, not a traceback."""
    try:
        r = subprocess.run(cmd, capture_output=True, text=True)
    except OSError as exc:
        return False, str(exc)
    return r.returncode == 0, r.stderr.strip()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--res", type=int, default=505)
    ap.add_argument("--out", default=os.path.join(root, "target", "shots"))
    ap.add_argument("--tile", type=int, default=800)
    ap.add_argument("--cols", type=int, default=2)
    ap.add_argument("--sheet", default="sheet.png")
    ap.add_argument("slugs", nargs="*")
    a = ap.parse_args()
    specs = os.path.join(root, "scenes", "specs")
    if not os.path.isdir(specs):
        sys.exit("scene-shots: no scene specs at %s" % specs)
    tir = os.path.join(root, "target", "release", "tir.exe" if os.name == "nt" else "tir")
    if not os.path.isfile(tir):
        sys.exit("scene-shots: %s not found; run `cargo build --release -p tir-cli` first" % tir)
    slugs = a.slugs or sorted(f[:-5] for f in os.listdir(specs) if f.endswith(".json"))
    os.makedirs(a.out, exist_ok=True)
    pngs, failed = [], 0
    for slug in slugs:
        spec_path = os.path.join(specs, f"{slug}.json")
        try:
            with open(spec_path, encoding="utf-8") as fh:
                spec = json.load(fh)
        except (OSError, ValueError) as exc:
            print(f"{slug}: FAILED\n{exc}")
            failed += 1
            continue
        proj = os.path.join(root, "scenes", f"{slug}.tir")
        ok, err = run([sys.executable, os.path.join(root, "scripts", "mkscene.py"), spec_path, proj])
        if not ok:
            print(f"{slug}: FAILED (mkscene)\n{err}")
            failed += 1
            continue
        cam = spec.get("camera", {})
        png = os.path.join(a.out, f"{slug}.png")
        ok, err = run([tir, "snapshot", proj, "--out", png, "--res", str(a.res),
                       "--pitch", str(cam.get("pitch", 24)), "--yaw", str(cam.get("yaw", 40)),
                       "--distance", str(cam.get("distance", 0.9))])
        if not ok:
            print(f"{slug}: FAILED\n{err}")
            failed += 1
            continue
        print(f"{slug}: ok")
        pngs.append(png)
    if pngs:
        ok, err = run([tir, "contact", "--out", os.path.join(a.out, a.sheet), "--tile", str(a.tile),
                       "--columns", str(a.cols)] + pngs)
        if not ok:
            print(f"contact sheet FAILED\n{err}")
            failed += 1
    if failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
