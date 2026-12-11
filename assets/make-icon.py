#!/usr/bin/env python3
"""Draws FolderSize's icon and packs it into an .icns for the macOS bundle.

Everything is rendered from signed distance fields, so the artwork stays crisp at any
size and the file can be regenerated after a colour tweak with one command:

    python3 assets/make-icon.py

Requires numpy and, for the .icns step, macOS `iconutil`. Writes assets/icon.png
(1024x1024, the editable master) and assets/FolderSize.icns.
"""

import os
import struct
import subprocess
import sys
import tempfile
import zlib

import numpy as np

S = 1024
MARGIN = 100
YY, XX = np.mgrid[0:S, 0:S].astype(np.float32) + 0.5

BG_TOP, BG_BOTTOM = "#34457C", "#0F131E"
BACK_TOP, BACK_BOTTOM = "#CF9819", "#A66B0D"
PLATE_TOP, PLATE_BOTTOM = "#F9CF66", "#DC9620"
BAR_FILL, BAR_TRACK = "#3B82F6", "#FFF4DC"


def rgb(text):
    text = text.lstrip("#")
    return np.array([int(text[i:i + 2], 16) for i in (0, 2, 4)], np.float32) / 255.0


def rounded_rect(cx, cy, half_w, half_h, rtl=0.0, rtr=0.0, rbr=0.0, rbl=0.0, r=None):
    """Signed distance to a rounded rectangle, one corner radius per quadrant."""
    if r is not None:
        rtl = rtr = rbr = rbl = r
    qx = XX - cx
    qy = YY - cy
    radius = np.where((qx < 0) & (qy < 0), rtl,
             np.where((qx >= 0) & (qy < 0), rtr,
             np.where((qx >= 0) & (qy >= 0), rbr, rbl)))
    dx = np.abs(qx) - (half_w - radius)
    dy = np.abs(qy) - (half_h - radius)
    outside = np.hypot(np.maximum(dx, 0.0), np.maximum(dy, 0.0))
    return outside + np.minimum(np.maximum(dx, dy), 0.0) - radius


def vertical_gradient(top, bottom, y0, y1):
    t = np.clip((YY - y0) / (y1 - y0), 0, 1)[..., None]
    return rgb(top) * (1 - t) + rgb(bottom) * t


def box_blur(mask, radius):
    radius = int(radius)
    if radius <= 0:
        return mask
    padded = np.pad(mask, radius, mode="constant")
    sums = np.cumsum(padded, axis=0)
    sums = np.vstack([np.zeros((1, sums.shape[1]), np.float32), sums])
    mask = (sums[2 * radius + 1:] - sums[:-2 * radius - 1]) / (2 * radius + 1)
    sums = np.cumsum(mask, axis=1)
    sums = np.hstack([np.zeros((sums.shape[0], 1), np.float32), sums])
    return (sums[:, 2 * radius + 1:] - sums[:, :-2 * radius - 1]) / (2 * radius + 1)


class Canvas:
    def __init__(self):
        self.color = np.zeros((S, S, 3), np.float32)
        self.alpha = np.zeros((S, S), np.float32)

    def paint(self, coverage, color, opacity=1.0):
        a = np.clip(coverage, 0.0, 1.0) * opacity
        fill = color if np.ndim(color) == 3 else np.broadcast_to(
            np.asarray(color, np.float32), (S, S, 3))
        self.color = fill * a[..., None] + self.color * (1 - a[..., None])
        self.alpha = a + self.alpha * (1 - a)

    def shape(self, sdf, color, opacity=1.0):
        self.paint(np.clip(0.5 - sdf, 0.0, 1.0), color, opacity)

    def shadow(self, sdf, blur, opacity):
        self.paint(box_blur(box_blur(np.clip(0.5 - sdf, 0.0, 1.0), blur), blur),
                   rgb("#000000"), opacity)

    def png(self):
        rgba = np.concatenate([np.clip(self.color, 0, 1), np.clip(self.alpha, 0, 1)[..., None]], 2)
        pixels = (rgba * 255.0 + 0.5).astype(np.uint8)
        raw = b"".join(b"\x00" + row.tobytes() for row in pixels)

        def chunk(tag, body):
            return (struct.pack(">I", len(body)) + tag + body
                    + struct.pack(">I", zlib.crc32(tag + body) & 0xFFFFFFFF))

        return (b"\x89PNG\r\n\x1a\n"
                + chunk(b"IHDR", struct.pack(">IIBBBBB", S, S, 8, 6, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9))
                + chunk(b"IEND", b""))


def draw():
    """Navy squircle holding an amber folder whose size bar is two thirds full."""
    left, right = 196, 828
    plate_l, plate_r, plate_t, plate_b = 214, 810, 440, 780

    def folder_silhouette(dy=0.0, dy_plate=0.0):
        tab = rounded_rect((left + 496) / 2, 396 + dy, (496 - left) / 2, 90, rtl=50, rtr=50)
        body = rounded_rect((left + right) / 2, 588 + dy, (right - left) / 2, 216, r=62)
        plate = rounded_rect((plate_l + plate_r) / 2, (plate_t + plate_b) / 2 + dy + dy_plate,
                             (plate_r - plate_l) / 2, (plate_b - plate_t) / 2, r=52)
        return np.minimum(tab, body), plate

    cv = Canvas()
    squircle = rounded_rect(512, 512, S / 2 - MARGIN, S / 2 - MARGIN, r=184)
    cv.shadow(rounded_rect(512, 512 + 10, S / 2 - MARGIN, S / 2 - MARGIN, r=184), 22, 0.22)
    cv.shape(squircle, vertical_gradient(BG_TOP, BG_BOTTOM, MARGIN, S - MARGIN))
    cv.shape(squircle, vertical_gradient("#50649F", BG_TOP, MARGIN, 470), 0.26)

    folder, plate = folder_silhouette()
    cv.shadow(folder_silhouette(dy=22)[0], 30, 0.22)
    cv.shape(folder, vertical_gradient(BACK_TOP, BACK_BOTTOM, 306, 804))

    cv.shadow(folder_silhouette(dy_plate=-7)[1], 16, 0.30)
    cv.shape(plate, vertical_gradient(PLATE_TOP, PLATE_BOTTOM, plate_t, plate_b))
    cv.shape(rounded_rect((plate_l + plate_r) / 2, plate_t + 4,
                          (plate_r - plate_l) / 2 - 46, 4, r=4), rgb("#FFFFFF"), 0.14)

    bar_y, bar_half, bar_h = 616, 252, 38
    cv.shape(rounded_rect(512, bar_y, bar_half, bar_h, r=bar_h), rgb(BAR_TRACK), 0.32)
    cv.shape(rounded_rect(512 - bar_half + 150, bar_y, 150, bar_h, rtl=bar_h, rbl=bar_h),
             rgb(BAR_FILL))
    return cv


def write_iconset(master_png, iconset):
    os.makedirs(iconset, exist_ok=True)
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            px = size * scale
            name = f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
            subprocess.run(["sips", "-z", str(px), str(px), master_png,
                            "--out", os.path.join(iconset, name)],
                           check=True, stdout=subprocess.DEVNULL)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    master = os.path.join(here, "icon.png")
    with open(master, "wb") as handle:
        handle.write(draw().png())
    print(f"wrote {master}")

    # Runtime icon (window on Windows/Linux, Dock tile on macOS): 256px is a 128pt
    # Retina Dock tile, and it keeps the RGBA buffer the app holds at start-up small.
    runtime = os.path.join(here, "icon-256.png")
    subprocess.run(["sips", "-z", "256", "256", master, "--out", runtime],
                   check=True, stdout=subprocess.DEVNULL)
    print(f"wrote {runtime}")

    if sys.platform != "darwin":
        print("skipping the .icns: iconutil is macOS only")
        return

    with tempfile.TemporaryDirectory() as tmp:
        iconset = os.path.join(tmp, "FolderSize.iconset")
        write_iconset(master, iconset)
        icns = os.path.join(here, "FolderSize.icns")
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", icns], check=True)
    print(f"wrote {icns}")


if __name__ == "__main__":
    main()
