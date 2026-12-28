#!/usr/bin/env python3
"""Generate assets/pullpilot.ico (multi-size, 32-bit BGRA DIB entries) and a
preview PNG, using only the Python standard library.

The icon is a filled rounded square (#D4621A) with two thick, round-capped
right-pointing chevrons (#120B06). Small sizes use grid-aligned strokes and a
wider gap so the two chevrons stay distinct.
"""
import math
import os
import struct
import zlib

BASE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
OUT = os.path.normpath(os.path.join(BASE, "pullpilot.ico"))
PREVIEW = os.path.normpath(os.path.join(BASE, "..", "dist", "pullpilot-icon-preview.png"))
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]

BG = (212, 98, 26)      # primary #D4621A
GLYPH = (18, 11, 6)     # on-primary #120B06
CORNER = 0.22           # corner radius as a fraction of the icon size

# Large-size geometry (fractions of the icon size).
STROKE = 0.105
GAP = 0.10
TOP = 0.30
BOTTOM = 0.70
GROUP_LEFT = 0.20       # chevrons span 60% of the width, centred
GROUP_RIGHT = 0.80

# Pixel-grid geometry for 16/20/24 px: (thickness px, paths in pixel coords).
# Coordinates and stroke widths are snapped so stroke edges land on the pixel
# grid; the 2 px gap keeps the chevrons from merging at small sizes.
SMALL = {
    16: (2.0, [
        [(4.0, 5.0), (6.0, 8.0), (4.0, 11.0)],
        [(10.0, 5.0), (12.0, 8.0), (10.0, 11.0)],
    ]),
    20: (3.0, [
        [(5.5, 6.5), (7.5, 10.0), (5.5, 13.5)],
        [(12.5, 6.5), (14.5, 10.0), (12.5, 13.5)],
    ]),
    24: (3.0, [
        [(6.5, 7.5), (9.5, 12.0), (6.5, 16.5)],
        [(14.5, 7.5), (17.5, 12.0), (14.5, 16.5)],
    ]),
}


def rrect(x, y, cx, cy, hw, hh, r):
    """Signed distance to a rounded rectangle (negative inside)."""
    dx = abs(x - cx) - (hw - r)
    dy = abs(y - cy) - (hh - r)
    ax = dx if dx > 0 else 0.0
    ay = dy if dy > 0 else 0.0
    return math.hypot(ax, ay) + min(max(dx, dy), 0.0) - r


def seg_dist2(px, py, a, b):
    dx = b[0] - a[0]
    dy = b[1] - a[1]
    t = ((px - a[0]) * dx + (py - a[1]) * dy) / (dx * dx + dy * dy)
    if t < 0.0:
        t = 0.0
    elif t > 1.0:
        t = 1.0
    ex = a[0] + t * dx - px
    ey = a[1] + t * dy - py
    return ex * ex + ey * ey


def polyline_dist(px, py, points):
    best = float("inf")
    for a, b in zip(points, points[1:]):
        d2 = seg_dist2(px, py, a, b)
        if d2 < best:
            best = d2
    return math.sqrt(best)


def large_chevrons():
    r = STROKE / 2.0
    # Each chevron's visible width is its path width plus STROKE; the two gap
    # regions plus both visible widths fill 60% of the icon width.
    visible_w = (GROUP_RIGHT - GROUP_LEFT - GAP) / 2.0
    path_w = visible_w - STROKE
    x1 = GROUP_LEFT + r
    x2 = GROUP_RIGHT - r - path_w
    return [
        [(x1, TOP), (x1 + path_w, 0.5), (x1, BOTTOM)],
        [(x2, TOP), (x2 + path_w, 0.5), (x2, BOTTOM)],
    ]


LARGE = large_chevrons()


def sample_px(px, py, size):
    """Colour at a point in pixel coordinates, or None when transparent."""
    if rrect(px, py, size / 2.0, size / 2.0, size / 2.0, size / 2.0,
             CORNER * size) > 0.0:
        return None
    small = SMALL.get(size)
    if small:
        thickness, paths = small
        inside = any(polyline_dist(px, py, p) <= thickness / 2.0 for p in paths)
    else:
        inside = any(
            polyline_dist(px, py, [(x * size, y * size) for x, y in p])
            <= STROKE * size / 2.0
            for p in LARGE
        )
    return GLYPH if inside else BG


def render(size):
    ss = 8 if size <= 24 else (4 if size <= 64 else 3)
    n = ss * ss
    rgba = bytearray(size * size * 4)
    for py in range(size):
        for px in range(size):
            sr = sg = sb = cov = 0
            for sy in range(ss):
                for sx in range(ss):
                    x = px + (sx + 0.5) / ss
                    y = py + (sy + 0.5) / ss
                    c = sample_px(x, y, size)
                    if c is not None:
                        cov += 1
                        sr += c[0]
                        sg += c[1]
                        sb += c[2]
            i = (py * size + px) * 4
            if cov:
                rgba[i] = sr // cov
                rgba[i + 1] = sg // cov
                rgba[i + 2] = sb // cov
                rgba[i + 3] = int(round(255 * cov / n))
    return bytes(rgba)


def dib(size, rgba):
    w = h = size
    mask_row = ((w + 31) // 32) * 4
    mask = b"\x00" * (mask_row * h)
    header = struct.pack(
        "<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, w * h * 4 + len(mask), 0, 0, 0, 0
    )
    rows = bytearray()
    for y in range(h - 1, -1, -1):
        row = rgba[y * w * 4:(y + 1) * w * 4]
        for x in range(w):
            r, g, b, a = row[x * 4:x * 4 + 4]
            rows += bytes((b, g, r, a))
    return header + bytes(rows) + mask


# Tiny 3x5 digit font for the preview labels.
DIGITS = {
    "0": ("111", "101", "101", "101", "111"),
    "1": ("010", "110", "010", "010", "111"),
    "2": ("111", "001", "111", "100", "111"),
    "3": ("111", "001", "111", "001", "111"),
    "4": ("101", "101", "111", "001", "001"),
    "5": ("111", "100", "111", "001", "111"),
    "6": ("111", "100", "111", "101", "111"),
    "7": ("111", "001", "010", "010", "010"),
    "8": ("111", "101", "111", "101", "111"),
    "9": ("110", "101", "111", "001", "110"),
}


def label_width(text, scale):
    return len(text) * (3 * scale + 2) - 2


def draw_label(canvas, width, x, y, text, color, scale=2):
    for ci, ch in enumerate(text):
        rows = DIGITS[ch]
        ox = x + ci * (3 * scale + 2)
        for ry, row in enumerate(rows):
            for rx, bit in enumerate(row):
                if bit != "1":
                    continue
                for dy in range(scale):
                    for dx in range(scale):
                        px = ox + rx * scale + dx
                        py = y + ry * scale + dy
                        if 0 <= px < width:
                            o = py * width * 3 + px * 3
                            canvas[o:o + 3] = bytes(color)


def write_preview(rendered):
    gap = 28
    margin = 44
    pad_top = 18
    label_h = 10
    label_gap = 9
    band_h = pad_top + 256 + label_gap + label_h + 19
    cells = []
    for size in SIZES:
        cells.append(max(size, label_width(str(size), 2)))
    row_w = sum(cells) + gap * (len(SIZES) - 1)
    width = row_w + 2 * margin
    height = band_h * 2
    canvas = bytearray(width * height * 3)
    bands = [
        (0, (18, 11, 6), (181, 160, 138)),      # dark background / muted label
        (band_h, (245, 242, 236), (74, 57, 43)),  # light background / dark label
    ]
    for y0, bg, fg in bands:
        for y in range(y0, y0 + band_h):
            row = bytearray(bg) * width
            canvas[y * width * 3:(y + 1) * width * 3] = row
        x = margin
        baseline = y0 + pad_top + 256
        for size, cell in zip(SIZES, cells):
            img = rendered[size]
            ox = x + (cell - size) // 2
            oy = baseline - size
            for py in range(size):
                for px in range(size):
                    i = (py * size + px) * 4
                    r, g, b, a = img[i:i + 4]
                    if a == 0:
                        continue
                    if a == 255:
                        out_r, out_g, out_b = r, g, b
                    else:
                        # Straight alpha over the preview background.
                        inv = 255 - a
                        out_r = (r * a + bg[0] * inv + 127) // 255
                        out_g = (g * a + bg[1] * inv + 127) // 255
                        out_b = (b * a + bg[2] * inv + 127) // 255
                    o = ((oy + py) * width + ox + px) * 3
                    canvas[o] = out_r
                    canvas[o + 1] = out_g
                    canvas[o + 2] = out_b
            text = str(size)
            lx = x + (cell - label_width(text, 2)) // 2
            ly = y0 + pad_top + 256 + label_gap
            draw_label(canvas, width, lx, ly, text, fg)
            x += cell + gap
    raw = bytearray()
    stride = width * 3
    for y in range(height):
        raw.append(0)
        raw.extend(canvas[y * stride:(y + 1) * stride])

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )
    os.makedirs(os.path.dirname(PREVIEW), exist_ok=True)
    with open(PREVIEW, "wb") as f:
        f.write(png)
    return PREVIEW


def main():
    rendered = {size: render(size) for size in SIZES}
    entries = [(size, dib(size, rendered[size])) for size in SIZES]
    offset = 6 + 16 * len(entries)
    out = bytearray(struct.pack("<HHH", 0, 1, len(entries)))
    for size, data in entries:
        w = 0 if size >= 256 else size
        out += struct.pack("<BBBBHHII", w, w, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    for _, data in entries:
        out += data
    os.makedirs(BASE, exist_ok=True)
    with open(OUT, "wb") as f:
        f.write(out)
    preview = write_preview(rendered)
    print("wrote", OUT, len(out), "bytes")
    print("wrote", preview)


if __name__ == "__main__":
    main()
