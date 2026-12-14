#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Generate Tern's splash screens.

Writes the boot splash (one PNG per screen height, picked by the initramfs). By default
each is a black screen with "Tern" in plain white in the middle.
Pass --source with a picture (ideally 3840x2160) to use that instead; it is scaled to fit
each size and centred on black.

    tools/tern/make-splash.py                      # text splash
    tools/tern/make-splash.py --source art.png     # from your own picture

Run from the root of the tern repository. Needs Pillow (python3-pil).
"""

import argparse
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
BOOT_DIR = ROOT / "distributions/Tern/splash"

# Heights the initramfs looks for (splash-<height>.png, falling back to 1080).
BOOT_SIZES = [(1280, 720), (1024, 768), (1920, 1080), (1920, 1200), (3840, 2160)]

TEXT = "Tern"
# Host fonts (Ubuntu packages fonts-noto-core, fonts-dejavu-core).
FONT_CANDIDATES = [
    Path("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
    Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
]
# Text height as a fraction of the screen height.
TEXT_SCALE = 0.09


def find_font(path):
    for candidate in [path] if path else FONT_CANDIDATES:
        if candidate and Path(candidate).is_file():
            return Path(candidate)
    sys.exit("make-splash: no font found; pass --font /path/to/font.ttf")


def text_splash(size, font_path):
    width, height = size
    image = Image.new("RGB", size, "black")
    font = ImageFont.truetype(str(font_path), round(height * TEXT_SCALE))
    draw = ImageDraw.Draw(image)
    # "mm" anchors the middle of the text (horizontally and vertically) on the point.
    draw.text((width / 2, height / 2), TEXT, font=font, fill="white", anchor="mm")
    return image


def source_splash(size, source):
    image = Image.new("RGB", size, "black")
    art = source.copy()
    art.thumbnail(size, Image.Resampling.LANCZOS)
    image.paste(art, ((size[0] - art.width) // 2, (size[1] - art.height) // 2))
    return image


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source", type=Path, help="picture to use instead of the text")
    parser.add_argument("--font", type=Path, help="font for the text splash")
    args = parser.parse_args()

    if args.source:
        source = Image.open(args.source).convert("RGB")
        make = lambda size: source_splash(size, source)
    else:
        font = find_font(args.font)
        make = lambda size: text_splash(size, font)

    BOOT_DIR.mkdir(parents=True, exist_ok=True)
    for size in BOOT_SIZES:
        out = BOOT_DIR / f"splash-{size[1]}.png"
        make(size).save(out, optimize=True)
        print(f"wrote {out.relative_to(ROOT)} ({size[0]}x{size[1]})")


if __name__ == "__main__":
    main()
