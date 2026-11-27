#!/usr/bin/env python3
"""Draws four variants of an isometric book wearing headphones (SVG)."""
import math
import sys
from pathlib import Path

COS, SIN = math.cos(math.radians(30)), math.sin(math.radians(30))

VARIANTS = {
    "1-classic": dict(
        cover=("#5cc3f2", "#2486c4"), spine=("#1d6fa3", "#134f78"), edge="#0e3a59",
        band=("#4a5057", "#24282c"), cup=("#4f565e", "#1c1f23"), ring="#3daee9",
        deco="title", waves="#3daee9", flat=False),
    "2-character": dict(
        cover=("#5fd6a4", "#22a06b"), spine=("#1b8a5a", "#126645"), edge="#0b4a31",
        band=("#f4f4f4", "#c9ccd0"), cup=("#ffffff", "#c3c8cd"), ring="#ff7a59",
        deco="face", waves=None, flat=False),
    "3-warm": dict(
        cover=("#f2725c", "#c33b2e"), spine=("#a83226", "#7c2219"), edge="#5a160f",
        band=("#3b3f45", "#1d2023"), cup=("#4a4f56", "#1b1d20"), ring="#f5c04a",
        deco="play", waves="#f5c04a", flat=False),
    "4-flat": dict(
        cover=("#3a4048", "#3a4048"), spine=("#2a2f35", "#2a2f35"), edge="#1a1d21",
        band=("#3daee9", "#3daee9"), cup=("#3daee9", "#2b8fc4"), ring="#ffffff",
        deco="lines", waves="#3daee9", flat=True),
}

W, D, H = 0.86, 0.50, 1.12      # cover width, thickness, height
S = 96.0
CX, CY = 124.0, 178.0


def P(x, y, z):
    x -= W / 2
    y -= D / 2
    return (CX + (x - y) * COS * S, CY + (x + y) * SIN * S - z * S)


def attrs(a):
    return " ".join(f'{k.replace("_", "-")}="{v}"' for k, v in a.items())


def path(points, closed=False, **a):
    d = "M " + " L ".join(f"{x:.2f},{y:.2f}" for x, y in points) + (" Z" if closed else "")
    return f'<path d="{d}" {attrs(a)}/>'


def disk_yz(x, cy, cz, r, n=56):
    """Circle in a plane parallel to the narrow side faces (y-z plane)."""
    return [P(x, cy + r * math.cos(t), cz + r * math.sin(t)) for t in (2 * math.pi * i / n for i in range(n))]


def on_cover(u, v):
    """Point on the front cover (y = D) in cover coordinates (u across, v up), 0..1."""
    return P(u * W, D, v * H)


def build(name, c):
    out = []
    add = out.append
    g = lambda gid, a, b, x2="1", y2="1": (
        f'<linearGradient id="{gid}" x1="0" y1="0" x2="{x2}" y2="{y2}">'
        f'<stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>')
    add("<defs>" + g("cover", *c["cover"]) + g("spine", *c["spine"]) + g("band", *c["band"], x2="0")
        + g("pages", "#fbf6ea", "#e6dbc0", y2="0")
        + f'<radialGradient id="cup" cx="0.38" cy="0.32" r="0.8"><stop offset="0" stop-color="{c["cup"][0]}"/>'
          f'<stop offset="1" stop-color="{c["cup"][1]}"/></radialGradient>'
        + '<radialGradient id="shadow"><stop offset="0" stop-color="#000" stop-opacity="0.32"/>'
          '<stop offset="1" stop-color="#000" stop-opacity="0"/></radialGradient></defs>')

    edge = dict(stroke=c["edge"], stroke_width="2", stroke_linejoin="round")
    sx, sy = P(W / 2, D / 2, 0)
    add(f'<ellipse cx="{sx:.1f}" cy="{sy + 4:.1f}" rx="{S * 0.80:.1f}" ry="{S * 0.25:.1f}" fill="url(#shadow)"/>')

    # Headphones geometry: band in the x-z plane at mid-thickness, cups on the side faces.
    YB = D / 2
    CUP_Z, CUP_R, OUT = H * 0.50, 0.27, 0.10
    TOP = H + 0.27

    def band(t):  # t: 0 = right cup (x = W side), pi = left cup (x = 0 side)
        rx = W / 2 + OUT + 0.02
        return (W / 2 + rx * math.cos(t), YB, CUP_Z + (TOP - CUP_Z) * math.sin(t) ** 0.5)

    left = [P(*band(math.pi * i / 80)) for i in range(40, 81)]
    right = [P(*band(math.pi * i / 80)) for i in range(0, 41)]
    band_dark = "#16181b" if not c["flat"] else c["edge"]

    # Left cup (behind the book, peeking out on the left) and the left half of the band.
    add(path(disk_yz(-OUT, YB, CUP_Z, CUP_R), True, fill="url(#cup)", stroke=band_dark, stroke_width="2"))
    add(path(left, fill="none", stroke=band_dark, stroke_width="15", stroke_linecap="round"))
    add(path(left, fill="none", stroke="url(#band)", stroke_width="10", stroke_linecap="round"))

    # Book: spine side (x = W), top page block, front cover (y = D).
    add(path([P(W, 0, 0), P(W, D, 0), P(W, D, H), P(W, 0, H)], True, fill="url(#spine)", **edge))
    T = 0.06
    add(path([P(0, 0, H), P(W, 0, H), P(W, D, H), P(0, D, H)], True, fill=c["spine"][1], **edge))
    add(path([P(0.03, T, H), P(W - 0.02, T, H), P(W - 0.02, D - T, H), P(0.03, D - T, H)], True, fill="url(#pages)"))
    for i in range(1, 7):
        y = T + (D - 2 * T) * i / 7
        add(path([P(0.06, y, H), P(W - 0.05, y, H)], stroke="#d3c5a2", stroke_width="0.9"))
    add(path([P(0, D, 0), P(W, D, 0), P(W, D, H), P(0, D, H)], True, fill="url(#cover)", **edge))
    if not c["flat"]:
        add(path([P(0.02, D, H - 0.025), P(W - 0.02, D, H - 0.025)], stroke="#ffffff", stroke_opacity="0.45", stroke_width="2"))

    # Cover decoration.
    deco = c["deco"]
    white = dict(fill="#ffffff")
    if deco == "title":
        add(path([on_cover(.16, .86), on_cover(.84, .86), on_cover(.84, .74), on_cover(.16, .74)], True, fill_opacity="0.9", **white))
        for v, a, b in ((.58, .22, .78), (.48, .30, .70)):
            add(path([on_cover(a, v), on_cover(b, v)], stroke="#ffffff", stroke_opacity="0.55", stroke_width="4", stroke_linecap="round"))
        add(path([on_cover(.25, .14), on_cover(.75, .14)], stroke="#ffffff", stroke_opacity="0.55", stroke_width="4", stroke_linecap="round"))
    elif deco == "face":
        for u in (.32, .68):  # eyes
            pts = [on_cover(u + .075 * math.cos(t), .62 + .065 * math.sin(t)) for t in (2 * math.pi * i / 40 for i in range(40))]
            add(path(pts, True, fill="#ffffff"))
            pts = [on_cover(u + .035 + .035 * math.cos(t), .60 + .035 * math.sin(t)) for t in (2 * math.pi * i / 30 for i in range(30))]
            add(path(pts, True, fill="#1d2b25"))
        smile = [on_cover(.5 + .17 * math.cos(t), .42 + .10 * math.sin(t)) for t in (math.radians(a) for a in range(200, 341, 6))]
        add(path(smile, fill="none", stroke="#ffffff", stroke_width="5", stroke_linecap="round"))
        for u in (.2, .8):  # cheeks
            pts = [on_cover(u + .06 * math.cos(t), .43 + .035 * math.sin(t)) for t in (2 * math.pi * i / 30 for i in range(30))]
            add(path(pts, True, fill="#ff9f86", fill_opacity="0.7"))
    elif deco == "play":
        circ = [on_cover(.5 + .26 * math.cos(t), .52 + .21 * math.sin(t)) for t in (2 * math.pi * i / 60 for i in range(60))]
        add(path(circ, True, fill="none", stroke=c["ring"], stroke_width="4"))
        add(path([on_cover(.43, .64), on_cover(.43, .40), on_cover(.63, .52)], True, fill=c["ring"]))
        add(path([on_cover(.18, .88), on_cover(.82, .88)], stroke=c["ring"], stroke_width="4", stroke_linecap="round"))
        add(path([on_cover(.18, .12), on_cover(.82, .12)], stroke=c["ring"], stroke_width="4", stroke_linecap="round"))
    elif deco == "lines":
        for v, a, b in ((.80, .18, .82), (.70, .18, .62)):
            add(path([on_cover(a, v), on_cover(b, v)], stroke="#3daee9", stroke_width="6", stroke_linecap="round"))
        for v in (.50, .42, .34, .26):
            add(path([on_cover(.18, v), on_cover(.82, v)], stroke="#ffffff", stroke_opacity="0.25", stroke_width="4", stroke_linecap="round"))

    # Right half of the band and the right cup (on the spine side, in front).
    add(path(right, fill="none", stroke=band_dark, stroke_width="15", stroke_linecap="round"))
    add(path(right, fill="none", stroke="url(#band)", stroke_width="10", stroke_linecap="round"))
    if not c["flat"]:
        hl = [P(*band(math.pi * i / 80)) for i in range(26, 55)]
        add(path(hl, fill="none", stroke="#ffffff", stroke_opacity="0.35", stroke_width="2.5", stroke_linecap="round"))
    add(path(disk_yz(W + 0.02, YB, CUP_Z, CUP_R * 0.92), True, fill=band_dark))           # cushion
    add(path(disk_yz(W + OUT, YB, CUP_Z, CUP_R), True, fill="url(#cup)", stroke=band_dark, stroke_width="2"))
    add(path(disk_yz(W + OUT + 0.005, YB, CUP_Z, CUP_R * 0.58), True, fill="none", stroke=c["ring"], stroke_width="3.5"))

    if c["waves"]:
        for i, r in enumerate((0.40, 0.53)):
            arc = [P(W + OUT, YB + r * math.cos(t), CUP_Z + r * math.sin(t)) for t in (math.radians(a) for a in range(-40, 41, 5))]
            # Waves radiate toward the viewer's right: mirror across the cup centre in y.
            arc = [P(W + OUT + 0.0, YB - r * math.cos(t), CUP_Z + r * math.sin(t)) for t in (math.radians(a) for a in range(-40, 41, 5))]
            add(path(arc, fill="none", stroke=c["waves"], stroke_width="4.5", stroke_linecap="round",
                     stroke_opacity=f"{0.95 - 0.35 * i:.2f}"))

    svg = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">\n'
           + "\n".join(out) + "\n</svg>\n")
    return svg


if __name__ == "__main__":
    out_dir = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    for name, cfg in VARIANTS.items():
        (out_dir / f"icon-{name}.svg").write_text(build(name, cfg))
        print("wrote", out_dir / f"icon-{name}.svg")
