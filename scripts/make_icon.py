#!/usr/bin/env python3
"""Generate assets/pullpilot.ico (multi-size, 32-bit BGRA DIB entries) with only the stdlib."""
import math
import os
import struct

BASE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
OUT = os.path.normpath(os.path.join(BASE, "pullpilot.ico"))
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]

TOP = (79, 70, 229)      # indigo-600
BOTTOM = (37, 99, 235)   # blue-600
WHITE = (255, 255, 255)

A = (0.50, 0.685)        # arrow head apex
B = (0.305, 0.435)       # arrow head left base
C = (0.695, 0.435)       # arrow head right base


def rrect(x, y, cx, cy, hw, hh, r):
    """Signed distance to a rounded rectangle (negative inside)."""
    dx = abs(x - cx) - (hw - r)
    dy = abs(y - cy) - (hh - r)
    ax = dx if dx > 0 else 0.0
    ay = dy if dy > 0 else 0.0
    return math.hypot(ax, ay) + min(max(dx, dy), 0.0) - r


def in_triangle(px, py, p1, p2, p3):
    def sign(a, b, c):
        return (a[0] - c[0]) * (b[1] - c[1]) - (b[0] - c[0]) * (a[1] - c[1])
    d1 = sign((px, py), p1, p2)
    d2 = sign((px, py), p2, p3)
    d3 = sign((px, py), p3, p1)
    neg = d1 < 0 or d2 < 0 or d3 < 0
    pos = d1 > 0 or d2 > 0 or d3 > 0
    return not (neg and pos)


def sample(u, v):
    """Colour at a point of the unit square, or None when transparent."""
    if rrect(u, v, 0.5, 0.5, 0.47, 0.47, 0.21) > 0.0:
        return None
    bg = tuple(int(round(TOP[i] + (BOTTOM[i] - TOP[i]) * v)) for i in range(3))
    glyph = (
        rrect(u, v, 0.5, 0.405, 0.058, 0.165, 0.035) <= 0.0     # arrow shaft
        or in_triangle(u, v, A, B, C)                           # arrow head
        or rrect(u, v, 0.5, 0.805, 0.245, 0.052, 0.05) <= 0.0   # tray bar
    )
    return WHITE if glyph else bg


def render(size):
    ss = 4 if size <= 64 else 2
    n = ss * ss
    rgba = bytearray(size * size * 4)
    for py in range(size):
        for px in range(size):
            sr = sg = sb = cov = 0
            for sy in range(ss):
                for sx in range(ss):
                    u = (px + (sx + 0.5) / ss) / size
                    v = (py + (sy + 0.5) / ss) / size
                    c = sample(u, v)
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


def main():
    entries = [(size, dib(size, render(size))) for size in SIZES]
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
    print("wrote", OUT, len(out), "bytes")


if __name__ == "__main__":
    main()
