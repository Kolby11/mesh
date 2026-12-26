#!/usr/bin/env python3
"""Draws the glossy title bar skin of @mesh/frutiger-aero.

Original artwork: gel-like orb buttons on a two-tone gloss bar, computed from
the palettes below. Needs only the standard library.

    tools/hyprland-titlebars/skins/aero.py [theme directory]
"""

import math
import pathlib
import struct
import sys
import zlib

BAR = 30
CORNER = 10
RADIUS = 8
FRAME = 6
BUTTON = 21
SAMPLES = 4

PALETTES = {
    "day": {
        "active": {
            "edge": "#2f7eae", "shine": "#ffffff", "top": "#d5f0fd", "gloss": "#9fd8f5",
            "body": "#5db4e2", "glow": "#a6e6f7", "seam": "#2f7eae",
        },
        "inactive": {
            "edge": "#92b4c7", "shine": "#ffffff", "top": "#f2f9fd", "gloss": "#e0eef6",
            "body": "#c9deea", "glow": "#dcecf4", "seam": "#92b4c7",
        },
        "orb": {"close": "#d8402c", "minimize": "#2790cf", "maximize": "#4aa52e", "idle": "#8fb0c4"},
    },
    "night": {
        "active": {
            "edge": "#04182a", "shine": "#8fdcff", "top": "#4f9ac8", "gloss": "#2a76a6",
            "body": "#0f4468", "glow": "#1f7ba6", "seam": "#04182a",
        },
        "inactive": {
            "edge": "#081622", "shine": "#5d7f95", "top": "#33526a", "gloss": "#26425a",
            "body": "#152c3e", "glow": "#1f3d54", "seam": "#081622",
        },
        "orb": {"close": "#d64a35", "minimize": "#1f8ac8", "maximize": "#4ba336", "idle": "#3c5a70"},
    },
}


def rgb(text):
    return tuple(int(text[i:i + 2], 16) / 255 for i in (1, 3, 5))


def mix(a, b, t):
    t = min(1.0, max(0.0, t))
    return tuple(x + (y - x) * t for x, y in zip(a, b))


WHITE = (1.0, 1.0, 1.0)
BLACK = (0.0, 0.0, 0.0)


def write_png(path, width, height, shade):
    """`shade(x, y)` returns (r, g, b, a) or None; SAMPLES² of them make a pixel."""
    rows = bytearray()
    step = 1 / SAMPLES
    for py in range(height):
        rows.append(0)
        for px in range(width):
            r = g = b = a = 0.0
            for sy in range(SAMPLES):
                for sx in range(SAMPLES):
                    color = shade(px + (sx + 0.5) * step, py + (sy + 0.5) * step)
                    if color:
                        r += color[0] * color[3]
                        g += color[1] * color[3]
                        b += color[2] * color[3]
                        a += color[3]
            if a > 0:
                rows += bytes(round(255 * v) for v in (r / a, g / a, b / a, a / SAMPLES**2))
            else:
                rows += b"\0\0\0\0"

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + chunk(b"IEND", b"")
    )


def bar_color(p, y):
    """The bar's vertical profile: a gloss half, a hard horizon, a glowing body."""
    if y > BAR - 1:
        return p["seam"]
    horizon = BAR * 0.46
    if y < horizon:
        return mix(p["top"], p["gloss"], y / horizon)
    t = (y - horizon) / (BAR - 1 - horizon)
    return mix(p["body"], p["glow"], t * t)


def title(p, side):
    """The bar slice; `side` is -1 for the left end, 1 for the right, 0 between."""
    width = CORNER if side else 1

    def shade(x, y):
        # Depth below the rounded outline, measured from the outer side.
        outer = x if side < 0 else width - x if side > 0 else RADIUS
        if outer < RADIUS and y < RADIUS:
            depth = RADIUS - math.hypot(RADIUS - outer, RADIUS - y)
            if depth < 0:
                return None
        else:
            depth = min(outer, y) if side else y
        color = bar_color(p, y)
        if depth < 1:
            color = p["edge"]
        elif depth < 2:
            color = mix(color, p["shine"], 0.75 if y < BAR * 0.6 else 0.35)
        return (*color, 1.0)

    return width, shade


def frame_color(p, depth):
    """Across the frame from the outside (0) to the window (FRAME)."""
    if depth < 1 or depth > FRAME - 1:
        return p["edge"]
    if depth < 2:
        return mix(p["glow"], p["shine"], 0.5)
    return mix(p["glow"], p["body"], (depth - 2) / (FRAME - 3))


def orb(color, glyph, ink, lift, inset):
    """A gel button: a sphere with a bright cap, a lower glow and a glyph."""
    center = BUTTON / 2
    radius = 9.5 - inset

    def shade(x, y):
        dx, dy = x - center, y - center
        distance = math.hypot(dx, dy)
        if distance > radius:
            # A one pixel contact shadow keeps the orb off the bar.
            below = math.hypot(dx, dy - 1)
            return (*BLACK, 0.22) if below < radius else None
        edge = mix(color, BLACK, 0.45)
        if distance > radius - 1:
            return (*edge, 1.0)
        v = (dy + radius) / (2 * radius)
        body = mix(mix(color, BLACK, 0.12), mix(color, WHITE, 0.55), max(0.0, v - 0.35) ** 1.3 * 1.5)
        cap = math.hypot(dx / 0.86, (dy + radius * 0.52) / 0.5)
        if cap < radius:
            body = mix(body, WHITE, 0.72 - 0.42 * v / 0.5)
        body = mix(body, WHITE, lift) if lift >= 0 else mix(body, BLACK, -lift)
        if glyph(dx, dy):
            return (*ink, 1.0)
        # The glyph's lower shadow keeps it readable on the bright cap.
        if glyph(dx, dy - 1):
            return (*mix(body, BLACK, 0.4), 1.0)
        return (*body, 1.0)

    return shade


def close_glyph(x, y):
    return max(abs(x), abs(y)) < 3.9 and min(abs(x - y), abs(x + y)) < 1.35


def minimize_glyph(x, y):
    return abs(x) < 4 and 1.5 < y < 3.5


def box(x, y, left, top, right, bottom):
    inside = left < x < right and top < y < bottom
    return inside and not (left + 1 < x < right - 1 and top + 2 < y < bottom - 1)


def maximize_glyph(x, y):
    return box(x, y, -4, -3.5, 4, 3.5)


def restore_glyph(x, y):
    if -4 < x < 2 and -1.5 < y < 3.5:
        return box(x, y, -4, -1.5, 2, 3.5)
    return box(x, y, -2, -4, 4, 1)


GLYPHS = {
    "close": ("close", close_glyph),
    "minimize": ("minimize", minimize_glyph),
    "maximize": ("maximize", maximize_glyph),
    "restore": ("maximize", restore_glyph),
}


def draw(palette, target):
    target.mkdir(parents=True, exist_ok=True)
    for state in ("active", "inactive"):
        p = {name: rgb(value) for name, value in palette[state].items()}
        for suffix, side in (("", 0), ("-left", -1), ("-right", 1)):
            width, shade = title(p, side)
            write_png(target / f"title-{state}{suffix}.png", width, BAR, shade)
        frames = {
            "left": (FRAME, 1, lambda x, y: x),
            "right": (FRAME, 1, lambda x, y: FRAME - x),
            "bottom": (1, FRAME, lambda x, y: FRAME - y),
            "bottom-left": (FRAME, FRAME, lambda x, y: min(x, FRAME - y)),
            "bottom-right": (FRAME, FRAME, lambda x, y: min(FRAME - x, FRAME - y)),
        }
        for name, (width, height, depth) in frames.items():
            write_png(
                target / f"frame-{state}-{name}.png", width, height,
                lambda x, y, depth=depth: (*frame_color(p, depth(x, y)), 1.0),
            )
    colors = {name: rgb(value) for name, value in palette["orb"].items()}
    for name, (role, glyph) in GLYPHS.items():
        states = {
            "": (colors[role], WHITE, 0.0, 0),
            "-hover": (colors[role], WHITE, 0.22, 0),
            "-pressed": (colors[role], WHITE, -0.25, 0.5),
            "-inactive": (colors["idle"], WHITE, 0.0, 0),
            "-inactive-hover": (colors[role], WHITE, 0.12, 0),
        }
        for suffix, (color, ink, lift, inset) in states.items():
            write_png(target / f"{name}{suffix}.png", BUTTON, BUTTON, orb(color, glyph, ink, lift, inset))


def main():
    here = pathlib.Path(__file__).resolve()
    theme = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else here.parents[3] / "modules/themes/frutiger-aero"
    for name, palette in PALETTES.items():
        draw(palette, theme / "titlebar" / name)


if __name__ == "__main__":
    main()
