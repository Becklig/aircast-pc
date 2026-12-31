#!/usr/bin/env python3
"""Génère les icônes d'AirCast PC (PNG, ICO) depuis le logo source.

Le logo source est `assets/logo-source.png` (carré arrondi sur fond
transparent). Le script le recadre sur son contenu, ajoute une petite marge
puis décline toutes les tailles utilisées par l'application et les paquets.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
SOURCE = ASSETS / "logo-source.png"
SIZE = 512
MARGIN = 0.045


def load_logo() -> Image.Image:
    """Charge le logo source et retire la marge transparente autour."""
    source = Image.open(SOURCE).convert("RGBA")
    bbox = source.getchannel("A").point(lambda value: 255 if value >= 8 else 0).getbbox()
    if bbox is not None:
        source = source.crop(bbox)
    return source


def resized_with_margin(source: Image.Image, size: int) -> Image.Image:
    """Place le logo centré dans un carré transparent avec une marge régulière."""
    inner = max(1, round(size * (1.0 - 2.0 * MARGIN)))
    resized = source.resize((inner, inner), Image.LANCZOS)
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    offset = (size - inner) // 2
    canvas.paste(resized, (offset, offset))
    return canvas


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    source = load_logo()

    sizes = {
        "icon.png": 256,
        "icon-512.png": SIZE,
        "icon-128.png": 128,
        "icon-64.png": 64,
        "icon-48.png": 48,
        "icon-32.png": 32,
    }
    for name, size in sizes.items():
        resized_with_margin(source, size).save(ASSETS / name, optimize=True)

    ico_sizes = [16, 24, 32, 48, 64, 128, 256]
    ico_images = [resized_with_margin(source, size) for size in ico_sizes]
    ico_images[-1].save(
        ASSETS / "icon.ico",
        format="ICO",
        sizes=[(size, size) for size in ico_sizes],
        append_images=ico_images[:-1],
    )

    print("Icônes générées dans", ASSETS)


if __name__ == "__main__":
    main()
