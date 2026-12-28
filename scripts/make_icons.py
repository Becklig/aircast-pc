#!/usr/bin/env python3
"""Génère les icônes d'AirCast PC (PNG, ICO) sans dépendance autre que Pillow."""

from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"

SS = 4  # supersampling
SIZE = 1024
C = SIZE * SS


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def make_master() -> Image.Image:
    # Dégradé diagonal violet-bleu -> cyan (calculé en 1024 puis agrandi).
    base = 1024
    grad_small = Image.new("RGB", (base, base))
    px = grad_small.load()
    c1 = (92, 84, 255)
    c2 = (32, 190, 226)
    c3 = (64, 120, 255)
    for y in range(base):
        for x in range(base):
            t = (x + y) / (2 * base)
            # Trois points : violet -> bleu -> cyan
            if t < 0.55:
                u = t / 0.55
                col = tuple(int(lerp(c1[i], c3[i], u)) for i in range(3))
            else:
                u = (t - 0.55) / 0.45
                col = tuple(int(lerp(c3[i], c2[i], u)) for i in range(3))
            px[x, y] = col
    grad = grad_small.resize((C, C), Image.BICUBIC)

    # Halo lumineux en haut à gauche.
    glow = Image.new("L", (C, C), 0)
    gd = ImageDraw.Draw(glow)
    gd.ellipse((-C * 0.25, -C * 0.35, C * 0.75, C * 0.65), fill=90)
    glow = glow.filter(ImageFilter.GaussianBlur(C * 0.10))
    white = Image.new("RGB", (C, C), (255, 255, 255))
    grad = Image.composite(white, grad, glow.point(lambda v: int(v * 0.35)))

    # Masque carré arrondi.
    mask = Image.new("L", (C, C), 0)
    md = ImageDraw.Draw(mask)
    margin = int(C * 0.045)
    radius = int(C * 0.225)
    md.rounded_rectangle((margin, margin, C - margin, C - margin), radius=radius, fill=255)

    icon = Image.new("RGBA", (C, C), (0, 0, 0, 0))
    icon.paste(grad, (0, 0), mask)

    # Symbole de diffusion (point + trois arcs) en blanc.
    draw = ImageDraw.Draw(icon)
    ox, oy = C * 0.285, C * 0.735
    dot_r = C * 0.058
    draw.ellipse((ox - dot_r, oy - dot_r, ox + dot_r, oy + dot_r), fill=(255, 255, 255, 255))

    arcs = [(0.205, 0.064, 250), (0.355, 0.058, 235), (0.505, 0.052, 220)]
    for radius_f, width_f, alpha in arcs:
        r = C * radius_f
        w = C * width_f
        bbox = (ox - r, oy - r, ox + r, oy + r)
        draw.arc(bbox, start=-90, end=0, fill=(255, 255, 255, alpha), width=int(w))
        # Extrémités arrondies
        for ang_deg in (-90, 0):
            ang = math.radians(ang_deg)
            ex, ey = ox + r * math.cos(ang), oy + r * math.sin(ang)
            cap = w / 2
            draw.ellipse((ex - cap, ey - cap, ex + cap, ey + cap), fill=(255, 255, 255, alpha))

    # Légère ombre interne en bas pour donner du relief.
    shade = Image.new("L", (C, C), 0)
    sd = ImageDraw.Draw(shade)
    sd.rectangle((0, int(C * 0.62), C, C), fill=60)
    shade = shade.filter(ImageFilter.GaussianBlur(C * 0.06))
    shade = Image.composite(shade, Image.new("L", (C, C), 0), mask)
    dark = Image.new("RGBA", (C, C), (10, 20, 60, 255))
    icon = Image.composite(dark, icon, shade.point(lambda v: int(v * 0.30)))

    return icon


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    master = make_master().resize((SIZE, SIZE), Image.LANCZOS)

    sizes = {
        "icon.png": 256,
        "icon-512.png": 512,
        "icon-128.png": 128,
        "icon-64.png": 64,
        "icon-48.png": 48,
        "icon-32.png": 32,
    }
    for name, size in sizes.items():
        master.resize((size, size), Image.LANCZOS).save(ASSETS / name)

    ico_sizes = [16, 24, 32, 48, 64, 128, 256]
    ico_images = [master.resize((s, s), Image.LANCZOS) for s in ico_sizes]
    ico_images[-1].save(ASSETS / "icon.ico", format="ICO", sizes=[(s, s) for s in ico_sizes], append_images=ico_images[:-1])

    print("Icônes générées dans", ASSETS)


if __name__ == "__main__":
    main()
