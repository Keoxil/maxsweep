"""Draws the DMG window background (660x420 pt, saved @2x) in MaxSweep's style.

Layout (points): app icon at (170, 205), Applications at (490, 205).
Usage: python3 scripts/make-dmg-background.py assets/dmg-background.png
"""
import sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont

S = 2  # retina
W, H = 660 * S, 420 * S
out = sys.argv[1] if len(sys.argv) > 1 else "dmg-background.png"

img = Image.new("RGB", (W, H), (10, 10, 13))
d = ImageDraw.Draw(img)

# Subtle vertical gradient
for y in range(H):
    t = y / H
    c = int(20 - 10 * t)
    d.line([(0, y), (W, y)], fill=(c, c, c + 4))

# The disk-map motif along the bottom: coloured columns fading into empty ones.
palette = [(0x8B, 0x3D, 0xFF), (0xFF, 0x2E, 0x88), (0x2F, 0x6B, 0xFF),
           (0x3D, 0xD6, 0x5A), (0x22, 0xC7, 0xE0), (0xFF, 0xD6, 0x2E)]
cell, gap, rows = 9 * S, 4 * S, 3
cols = (W - 40 * S) // (cell + gap)
x0 = (W - cols * (cell + gap) + gap) // 2
y0 = H - 34 * S - rows * (cell + gap)
filled_cols = cols * 2 // 5
glow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
g = ImageDraw.Draw(glow)
for col in range(cols):
    for row in range(rows):
        x = x0 + col * (cell + gap)
        y = y0 + row * (cell + gap)
        box = [x, y, x + cell, y + cell]
        if col < filled_cols:
            c = palette[min(col * len(palette) // filled_cols, len(palette) - 1)]
            g.rounded_rectangle(box, radius=2 * S, fill=c + (110,))
            d.rounded_rectangle(box, radius=2 * S, fill=c)
        else:
            d.rounded_rectangle(box, radius=2 * S, fill=(22, 22, 27), outline=(34, 34, 41))
img.paste(Image.alpha_composite(img.convert("RGBA"), glow.filter(ImageFilter.GaussianBlur(6 * S))).convert("RGB"))
d = ImageDraw.Draw(img)
# redraw crisp squares over the glow
for col in range(filled_cols):
    for row in range(rows):
        x = x0 + col * (cell + gap)
        y = y0 + row * (cell + gap)
        c = palette[min(col * len(palette) // filled_cols, len(palette) - 1)]
        d.rounded_rectangle([x, y, x + cell, y + cell], radius=2 * S, fill=c)


def font(size, bold=False):
    for name in (["SFNS.ttf", "SF-Pro-Display-Bold.otf"] if bold else ["SFNS.ttf"]) + ["Helvetica.ttc"]:
        for base in ("/System/Library/Fonts/", "/Library/Fonts/"):
            try:
                return ImageFont.truetype(base + name, size * S)
            except OSError:
                pass
    return ImageFont.load_default()


def mono(size):
    try:
        return ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", size * S)
    except OSError:
        return font(size)


# Header text
d.text((W // 2, 44 * S), "MaxSweep", font=font(26, True), fill=(242, 242, 245), anchor="mm")
d.text((W // 2, 72 * S), "DRAG TO APPLICATIONS TO INSTALL", font=mono(11), fill=(128, 128, 140), anchor="mm")

# Arrow between the two icons (icons are drawn by Finder at y=205pt)
ay = 205 * S
ax0, ax1 = 250 * S, 410 * S
for i, x in enumerate(range(ax0, ax1, 14 * S)):
    d.rounded_rectangle([x, ay - 2 * S, x + 8 * S, ay + 2 * S], radius=2 * S, fill=(90, 90, 104))
d.polygon([(ax1 + 6 * S, ay), (ax1 - 8 * S, ay - 9 * S), (ax1 - 8 * S, ay + 9 * S)], fill=(150, 150, 165))

img.save(out)
print("background written to", out)
