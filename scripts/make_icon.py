# -*- coding: utf-8 -*-
"""生成 SnapCard 应用图标（纯手工程序化绘制，不使用 AI 生图或外部素材）。

设计：蓝紫渐变圆角方形底板 + 白色取景框四角 + 中央快门环与琥珀色捕获点。
所有几何均在 1024×1024 画布上计算，再高质量降采样到各尺寸与多尺寸 ICO。
"""
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ICON_DIR = ROOT / "src-tauri" / "icons"
ICON_DIR.mkdir(parents=True, exist_ok=True)

S = 1024


def rounded_mask(size, inset, radius, ss=4):
    """返回抗锯齿圆角矩形蒙版（4× 超采样后缩小）。"""
    m = Image.new("L", (size * ss, size * ss), 0)
    d = ImageDraw.Draw(m)
    d.rounded_rectangle(
        [inset * ss, inset * ss, (size - inset) * ss, (size - inset) * ss],
        radius=radius * ss,
        fill=255,
    )
    return m.resize((size, size), Image.LANCZOS)


def make_background():
    """对角蓝→靛紫渐变 + 左上柔光 + 右下深色晕染，裁进圆角底板。"""
    yy, xx = np.mgrid[0:S, 0:S].astype(np.float32)
    t = np.clip((xx * 0.42 + yy * 0.58) / S, 0.0, 1.0)
    # 三段渐变让过渡更通透
    stops = [(0.0, (52, 146, 255)), (0.52, (64, 116, 255)), (1.0, (98, 78, 255))]
    rgb = np.zeros((S, S, 3), dtype=np.float32)
    for i in range(len(stops) - 1):
        t0, c0 = stops[i]
        t1, c1 = stops[i + 1]
        w = np.clip((t - t0) / (t1 - t0), 0.0, 1.0)
        sel = (t >= t0) & (t <= t1)
        for k in range(3):
            rgb[..., k] = np.where(sel, c0[k] + (c1[k] - c0[k]) * w, rgb[..., k])

    # 左上柔光
    dist = np.sqrt((xx - 250) ** 2 + (yy - 180) ** 2) / 760.0
    glow = np.clip(1.0 - dist, 0.0, 1.0) ** 2 * 0.26
    rgb = rgb * (1 - glow[..., None]) + np.array([255, 255, 255], dtype=np.float32) * glow[..., None]
    # 右下深色晕染，增加体积
    dist2 = np.sqrt((xx - 900) ** 2 + (yy - 980) ** 2) / 760.0
    dark = np.clip(1.0 - dist2, 0.0, 1.0) ** 2 * 0.18
    rgb = rgb * (1 - dark[..., None]) + np.array([22, 22, 120], dtype=np.float32) * dark[..., None]

    arr = np.dstack([np.clip(rgb, 0, 255).astype(np.uint8), np.full((S, S), 255, dtype=np.uint8)])
    tile = Image.fromarray(arr, "RGBA")
    mask = rounded_mask(S, 34, 228)
    tile.putalpha(mask)
    return tile


def rounded_segment(draw, a, b, width, fill):
    draw.line([a, b], fill=fill, width=width)
    r = width / 2
    for px, py in (a, b):
        draw.ellipse([px - r, py - r, px + r, py + r], fill=fill)


def make_glyph_layer():
    """透明图层：白色取景框角标 + 白色快门环 + 琥珀色捕获点（带柔和投影）。"""
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    white = (255, 255, 255, 255)

    # 取景框四角：圆头粗线，路径为 L 形圆角折线
    left, right, top, bottom = 222, 802, 248, 776
    arm = 150
    w = 78
    r = w // 2
    corners = [
        [(left + arm, top), (left, top), (left, top + arm)],
        [(right - arm, top), (right, top), (right, top + arm)],
        [(left, bottom - arm), (left, bottom), (left + arm, bottom)],
        [(right, bottom - arm), (right, bottom), (right - arm, bottom)],
    ]
    for pts in corners:
        for i in range(len(pts) - 1):
            rounded_segment(d, pts[i], pts[i + 1], w, white)
        # L 形拐角处补圆，保证圆润过渡
        d.ellipse([pts[1][0] - r, pts[1][1] - r, pts[1][0] + r, pts[1][1] + r], fill=white)

    # 中央快门环（白）+ 琥珀色实心捕获点
    cx, cy = 512, 512
    ring_r, ring_w = 126, 52
    d.ellipse([cx - ring_r - ring_w / 2, cy - ring_r - ring_w / 2,
               cx + ring_r + ring_w / 2, cy + ring_r + ring_w / 2], fill=white)
    hole_r = ring_r - ring_w // 2
    # 用带透明度的挖孔方式：先画环，再把内圈挖掉为透明
    inner_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(inner_mask).ellipse([cx - hole_r, cy - hole_r, cx + hole_r, cy + hole_r], fill=255)
    # 环区域减去内孔；但外环以外的角标不能受影响，所以只处理环的方形范围
    box = (cx - hole_r, cy - hole_r, cx + hole_r, cy + hole_r)
    ring_region = layer.crop(box)
    rm = inner_mask.crop(box)
    ra = ring_region.split()[3]
    # 只在刚绘制的白色环是纯白的位置抠；但内部空区 alpha 为 0，保持 0
    new_alpha = Image.composite(Image.new("L", rm.size, 0), ra, rm)
    ring_region.putalpha(new_alpha)
    layer.paste(ring_region, box)

    dot = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    dd = ImageDraw.Draw(dot)
    dr = 62
    dd.ellipse([cx - dr, cy - dr, cx + dr, cy + dr], fill=(255, 186, 72, 255))
    # 捕获点上方一点高光
    dd.ellipse([cx - dr + 22, cy - dr + 14, cx + dr - 44, cy + dr - 70], fill=(255, 222, 148, 90))
    dd.ellipse([cx - 15, cy - 15, cx + 15, cy + 15], fill=(255, 246, 225, 255))
    dot = dot.filter(ImageFilter.GaussianBlur(0.6))
    layer = Image.alpha_composite(layer, dot)

    # 柔和投影（提高浅色任务栏上白线的层次）
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sh = layer.split()[3].filter(ImageFilter.GaussianBlur(14))
    shadow.putalpha(sh.point(lambda v: int(v * 0.32)))
    shadow = Image.eval(shadow, lambda v: v)
    # 给投影染色藏蓝
    tint = Image.new("RGBA", (S, S), (20, 24, 110, 255))
    tint.putalpha(shadow.split()[3])
    # 下移 12px
    shifted = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    shifted.paste(tint, (0, 12))
    return Image.alpha_composite(shifted, layer)


def compose():
    bg = make_background()
    # 内侧细高光描边
    hl = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hl)
    hd.rounded_rectangle([50, 50, S - 50, S - 50], radius=212, outline=(255, 255, 255, 64), width=10)
    hl = hl.filter(ImageFilter.GaussianBlur(0.5))
    hl.putalpha(Image.composite(hl.split()[3], Image.new("L", (S, S), 0), rounded_mask(S, 34, 228)))
    base = Image.alpha_composite(bg, hl)
    glyph = make_glyph_layer()
    final = Image.alpha_composite(base, glyph)
    # 图标边缘抗锯齿最终蒙版（保持外部完全透明）
    final.putalpha(rounded_mask(S, 34, 228))
    return final


img = compose()

# 主 PNG 图标（512）与 Tauri 约定尺寸
img.resize((512, 512), Image.LANCZOS).save(ICON_DIR / "icon.png")
img.resize((32, 32), Image.LANCZOS).save(ICON_DIR / "32x32.png")
img.resize((128, 128), Image.LANCZOS).save(ICON_DIR / "128x128.png")
img.resize((256, 256), Image.LANCZOS).save(ICON_DIR / "128x128@2x.png")
# 前端界面（设置页等）展示用：frontendDist 只能访问 src/，单独放一份 128px。
(ROOT / "src" / "icon.png").parent.mkdir(parents=True, exist_ok=True)
img.resize((128, 128), Image.LANCZOS).save(ROOT / "src" / "icon.png")

# 多尺寸 ICO：Windows 会按 DPI/场景选择最佳尺寸；包含 16–256。
ico_sizes = [(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)]
img.save(ICON_DIR / "icon.ico", format="ICO", sizes=ico_sizes)
print("icons written to", ICON_DIR)
