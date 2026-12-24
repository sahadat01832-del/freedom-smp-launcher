#!/usr/bin/env python3
"""Render studio-grade Freedom SMP Adaptive Icon & Brand Logo assets (4x supersampled)."""
import math
import os
from PIL import Image, ImageDraw, ImageFilter

RES = "/home/don/pumpkin-voice/android/res"
os.makedirs(f"{RES}/drawable-nodpi", exist_ok=True)
os.makedirs(f"{RES}/mipmap-xxxhdpi", exist_ok=True)
os.makedirs(f"{RES}/mipmap-xxhdpi", exist_ok=True)
os.makedirs(f"{RES}/mipmap-anydpi-v26", exist_ok=True)

def lerp_color(c1, c2, t):
    t = max(0.0, min(1.0, t))
    return tuple(int(round(a + (b - a) * t)) for a, b in zip(c1, c2))

def make_bg(size):
    """Deep royal-obsidian radial glow background with emerald & cyan energy aura."""
    img = Image.new("RGBA", (size, size), (6, 10, 20, 255))
    px = img.load()
    cx, cy = size * 0.5, size * 0.45
    max_r = size * 0.72
    for y in range(size):
        dy = y - cy
        for x in range(size):
            dx = x - cx
            dist = math.hypot(dx, dy) / max_r
            c_dist = math.hypot(x - size * 0.72, y - size * 0.25) / (size * 0.68)
            e_dist = math.hypot(x - size * 0.28, y - size * 0.74) / (size * 0.68)
            base = lerp_color((16, 30, 56), (6, 10, 19), min(1.0, dist ** 1.15))
            cg = max(0.0, 1.0 - c_dist) ** 2.1
            eg = max(0.0, 1.0 - e_dist) ** 2.2
            r = min(255, int(base[0] + cg * 18 + eg * 14))
            g = min(255, int(base[1] + cg * 68 + eg * 72))
            b = min(255, int(base[2] + cg * 92 + eg * 42))
            px[x, y] = (r, g, b, 255)
    return img

def draw_foreground(size):
    """Render Freedom SMP Emblem: Hex Shield + Freedom Wings + Bold 'F' Crest + Voice Wave Arcs."""
    S = size
    cx, cy = S / 2.0, S / 2.0
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    dg = ImageDraw.Draw(glow)

    # 1. Soft neon emerald + cyan ambient glow behind emblem
    r_h1 = S * 0.27
    dg.ellipse([cx - r_h1, cy - r_h1, cx + r_h1, cy + r_h1], fill=(16, 185, 129, 105))
    r_h2 = S * 0.21
    dg.ellipse([cx - r_h2, cy - r_h2 * 1.05, cx + r_h2, cy + r_h2 * 0.85], fill=(56, 189, 248, 110))
    glow = glow.filter(ImageFilter.GaussianBlur(radius=S * 0.055))
    layer = Image.alpha_composite(layer, glow)
    d = ImageDraw.Draw(layer)

    # 2. Outer Freedom Wings / Dual Acoustic Wave Arcs (cyan & emerald)
    for idx, (rad_f, alpha, col) in enumerate([
        (0.285, 210, (56, 189, 248)),
        (0.325, 130, (16, 185, 129)),
    ]):
        rr = S * rad_f
        box = [cx - rr, cy - rr, cx + rr, cy + rr]
        w = max(3, int(S * (0.015 - idx * 0.003)))
        d.arc(box, start=-34, end=34, fill=col + (alpha,), width=w)
        d.arc(box, start=146, end=214, fill=col + (alpha,), width=w)

    # Stylized symmetrical emerald/cyan freedom wing blades flanking the shield
    for side in (-1, 1):
        wing_top = [
            (cx + side * S * 0.145, cy - S * 0.085),
            (cx + side * S * 0.275, cy - S * 0.155),
            (cx + side * S * 0.235, cy - S * 0.055),
            (cx + side * S * 0.150, cy - S * 0.015),
        ]
        wing_mid = [
            (cx + side * S * 0.150, cy - S * 0.005),
            (cx + side * S * 0.255, cy - S * 0.038),
            (cx + side * S * 0.215, cy + S * 0.048),
            (cx + side * S * 0.140, cy + S * 0.058),
        ]
        d.polygon(wing_top, fill=(56, 189, 248, 235), outline=(186, 230, 253, 255))
        d.polygon(wing_mid, fill=(16, 185, 129, 235), outline=(167, 243, 208, 255))

    # 3. Royal Hexagonal Minecraft-inspired SMP Shield
    shield_outer = [
        (cx, cy - S * 0.245),
        (cx + S * 0.185, cy - S * 0.145),
        (cx + S * 0.165, cy + S * 0.095),
        (cx, cy + S * 0.245),
        (cx - S * 0.165, cy + S * 0.095),
        (cx - S * 0.185, cy - S * 0.145),
    ]
    d.polygon(shield_outer, fill=(11, 20, 36, 250))
    # Crisp glowing gold-emerald double border on shield
    d.line(shield_outer + [shield_outer[0]], fill=(245, 158, 11, 255), width=max(4, int(S * 0.014)), joint="curve")

    shield_inner = [
        (cx, cy - S * 0.212),
        (cx + S * 0.156, cy - S * 0.124),
        (cx + S * 0.140, cy + S * 0.080),
        (cx, cy + S * 0.210),
        (cx - S * 0.140, cy + S * 0.080),
        (cx - S * 0.156, cy - S * 0.124),
    ]
    d.polygon(shield_inner, fill=(15, 28, 49, 255))
    d.line(shield_inner + [shield_inner[0]], fill=(16, 185, 129, 210), width=max(2, int(S * 0.007)), joint="curve")

    # 4. Bold Geometric "F" Monogram for Freedom SMP (emerald-to-gold highlight)
    fx = cx - S * 0.082
    fy = cy - S * 0.132
    fw = S * 0.168
    fh = S * 0.228
    bar = S * 0.044

    # Vertical stem of F
    d.rounded_rectangle(
        [fx, fy, fx + bar, fy + fh],
        radius=bar * 0.28,
        fill=(248, 250, 252, 255),
    )
    # Top crossbar of F (angled emerald-cyan tip)
    d.rounded_rectangle(
        [fx, fy, fx + fw, fy + bar],
        radius=bar * 0.28,
        fill=(16, 185, 129, 255),
    )
    # Middle crossbar of F (gold accent)
    mid_y = fy + fh * 0.43
    d.rounded_rectangle(
        [fx, mid_y, fx + fw * 0.78, mid_y + bar * 0.88],
        radius=bar * 0.26,
        fill=(245, 158, 11, 255),
    )
    # Crisp glowing diamond gem at the top of shield
    gem_y = cy - S * 0.180
    gr = S * 0.019
    d.polygon(
        [(cx, gem_y - gr), (cx + gr, gem_y), (cx, gem_y + gr), (cx - gr, gem_y)],
        fill=(56, 189, 248, 255),
    )

    # 5. Compact 3-bar Voice Equalizer Pulse at bottom-right inside shield
    eq_x = cx + S * 0.024
    eq_y = cy + S * 0.072
    eq_w = S * 0.016
    eq_gap = S * 0.025
    heights = [0.036, 0.062, 0.042]
    colors = [(56, 189, 248, 255), (16, 185, 129, 255), (245, 158, 11, 255)]
    for i, (hf, col) in enumerate(zip(heights, colors)):
        bx = eq_x + i * eq_gap
        bh = S * hf
        d.rounded_rectangle(
            [bx, eq_y - bh * 0.5, bx + eq_w, eq_y + bh * 0.5],
            radius=eq_w * 0.5,
            fill=col,
        )

    return layer

BIG = 1024
bg_big = make_bg(BIG)
fg_big = draw_foreground(BIG)

fg_big.resize((432, 432), Image.Resampling.LANCZOS).save(f"{RES}/drawable-nodpi/ic_launcher_fg.png")
bg_big.resize((432, 432), Image.Resampling.LANCZOS).save(f"{RES}/drawable-nodpi/ic_launcher_bg_img.png")

composed = Image.alpha_composite(bg_big, fg_big)

def save_squircle(img, out_path, target_size):
    small = img.resize((target_size, target_size), Image.Resampling.LANCZOS)
    mask = Image.new("L", (target_size, target_size), 0)
    md = ImageDraw.Draw(mask)
    r = int(target_size * 0.24)
    md.rounded_rectangle([0, 0, target_size - 1, target_size - 1], radius=r, fill=255)
    out = Image.new("RGBA", (target_size, target_size), (0, 0, 0, 0))
    out.paste(small, (0, 0), mask)
    od = ImageDraw.Draw(out)
    od.rounded_rectangle(
        [1, 1, target_size - 2, target_size - 2],
        radius=r,
        outline=(245, 158, 11, 165),
        width=max(2, target_size // 64),
    )
    out.save(out_path)

save_squircle(composed, f"{RES}/mipmap-xxxhdpi/ic_launcher.png", 192)
save_squircle(composed, f"{RES}/mipmap-xxhdpi/ic_launcher.png", 144)
save_squircle(composed, f"{RES}/drawable-nodpi/brand_logo.png", 256)

print("Generated all Freedom SMP logo & adaptive icon assets!")
