# Hand-made material pushes for the headless material check (the Tir side of the contract, written by hand).
# Usage: python3 make_material_push.py <bridge folder>
# Copies the latest push into <bridge>/mat-1 and <bridge>/mat-2 and adds a 3-layer ue.material block with small
# generated textures named by content hash (tex-<sha256-16>.<ext>), as Tir writes them. mat-2 differs from
# mat-1 only in its tiling values. Rock uses one file as its colour and its roughness, and has a height map; Grass
# reads its roughness from the green channel (an ORM map). mat-3 is the same push with no material block (the
# student stopped using a material in Tir). Plain Python, no dependencies.
import hashlib
import json
import os
import shutil
import struct
import sys
import zlib


def png(w, h, pixel):
    """RGB 8-bit PNG bytes; pixel(x, y) -> (r, g, b)."""
    raw = b"".join(b"\0" + bytes(c for x in range(w) for c in pixel(x, y)) for y in range(h))

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def write_tex(folder, data):
    name = "tex-%s.png" % hashlib.sha256(data).hexdigest()[:16]
    with open(os.path.join(folder, name), "wb") as fh:
        fh.write(data)
    return name


def textures(folder):
    n = 64
    checker = lambda a, b: (lambda x, y: a if (x // 8 + y // 8) % 2 else b)
    return {
        "grass_albedo": write_tex(folder, png(n, n, checker((60, 110, 40), (80, 130, 50)))),
        "grass_normal": write_tex(folder, png(n, n, lambda x, y: (128 + (x % 16) * 2, 128, 255))),
        "grass_rough": write_tex(folder, png(n, n, lambda x, y: (220, 220, 220))),
        "rock_albedo": write_tex(folder, png(n, n, lambda x, y: ((x * 3 + y) % 256 // 2 + 60,) * 3)),
        "rock_normal": write_tex(folder, png(n, n, lambda x, y: (128, 128 + (y % 16) * 2, 255))),
        "rock_height": write_tex(folder, png(n, n, lambda x, y: ((x * 4) % 256,) * 3)),
    }


def material(t, grass_tiling, rock_tiling):
    return {
        "version": 1,
        "normal_convention": "opengl",
        "layers": [
            {"name": "Grass", "albedo": t["grass_albedo"], "normal": t["grass_normal"], "roughness": t["grass_rough"],
             "roughness_channel": "g",
             "tiling_m": grass_tiling, "tint": [1.0, 1.0, 1.0], "roughness_scale": 1.0, "blend": "weight",
             "sharpness": 0.5, "fallback": [0.22, 0.36, 0.12]},
            {"name": "Rock", "albedo": t["rock_albedo"], "normal": t["rock_normal"], "roughness": t["rock_albedo"],
             "height": t["rock_height"],
             "tiling_m": rock_tiling, "tint": [0.9, 0.9, 0.9], "roughness_scale": 0.8, "blend": "height",
             "sharpness": 0.6, "fallback": [0.34, 0.31, 0.28]},
            # No textures at all: fallback colour, flat normal, constant roughness.
            {"name": "Soil", "albedo": None, "normal": None, "roughness": None,
             "tiling_m": 3.0, "tint": [1.0, 1.0, 1.0], "roughness_scale": 1.0, "blend": "weight",
             "sharpness": 0.5, "fallback": [0.40, 0.41, 0.19]},
        ],
    }


def main():
    bridge = sys.argv[1]
    latest = json.load(open(os.path.join(bridge, "latest.json")))
    src_side = os.path.join(bridge, latest["sidecar"])
    src = os.path.dirname(src_side)
    for k, (grass, rock) in enumerate(((4.0, 6.0), (8.0, 9.0)), 1):
        dst = os.path.join(bridge, "mat-%d" % k)
        shutil.rmtree(dst, ignore_errors=True)
        shutil.copytree(src, dst)
        meta = json.load(open(os.path.join(dst, os.path.basename(src_side))))
        meta["ue"]["material"] = material(textures(dst), grass, rock)
        with open(os.path.join(dst, os.path.basename(src_side)), "w") as fh:
            json.dump(meta, fh, indent=1)
        print("material push %s: Grass tiling %g m, Rock tiling %g m" % (dst, grass, rock))
    dst = os.path.join(bridge, "mat-3")
    shutil.rmtree(dst, ignore_errors=True)
    shutil.copytree(src, dst)
    # Tir may send its starter material with every push: take it out, so this push has none.
    meta = json.load(open(os.path.join(dst, os.path.basename(src_side))))
    meta["ue"].pop("material", None)
    with open(os.path.join(dst, os.path.basename(src_side)), "w") as fh:
        json.dump(meta, fh, indent=1)
    print("material push %s: no material block" % dst)


if __name__ == "__main__":
    main()
