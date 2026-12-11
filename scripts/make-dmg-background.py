"""Draws the DMG window background in MaxSweep's style, at 1x and 2x.

Finder shows the background at the window size in points, so we make
background.png (660x420) and background@2x.png (1320x840) and combine them into
one multi-resolution TIFF with `tiffutil -cathidpicheck` (see make-dmg.sh).

Layout (points): app icon centred at (170, 196), Applications at (490, 196).
Finder writes icon names in dark text, so each icon sits on a light card.

Usage: python3 scripts/make-dmg-background.py assets/dmg-background
       -> assets/dmg-background.png and assets/dmg-background@2x.png
"""
import sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont

W_PT, H_PT = 660, 420
ICON_Y = 196          # centre of the icon row
LABEL_Y = 270         # centre of Finder's name label under a 112 pt icon
APP_X, APPS_X = 170, 490
PALETTE = [(0x8B, 0x3D, 0xFF), (0xFF, 0x2E, 0x88), (0x2F, 0x6B, 0xFF),
           (0x3D, 0xD6, 0x5A), (0x22, 0xC7, 0xE0), (0xFF, 0xD6, 0x2E)]


def font(size, s, bold=False):
    names = ["SFNS.ttf", "Helvetica.ttc"]
    for name in names:
        try:
            f = ImageFont.truetype("/System/Library/Fonts/" + name, size * s)
            if bold:
                try:
                    f.set_variation_by_name("Bold")
                except Exception:
                    pass
            return f
        except OSError:
            continue
    return ImageFont.load_default()


def mono(size, s):
    try:
        return ImageFont.truetype("/System/Library/Fonts/Menlo.ttc", size * s)
    except OSError:
        return font(size, s)


def draw(s):
    W, H = W_PT * s, H_PT * s
    img = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(img)
    for y in range(H):  # soft vertical gradient
        c = int(21 - 11 * y / H)
        d.line([(0, y), (W, y)], fill=(c, c, c + 4))

    # Title block, well above the icons
    d.text((W // 2, 46 * s), "MaxSweep", font=font(26, s, bold=True), fill=(242, 242, 245), anchor="mm")
    d.text((W // 2, 74 * s), "DRAG TO APPLICATIONS TO INSTALL", font=mono(10, s), fill=(122, 122, 136), anchor="mm")

    # A light card behind each icon and its name: Finder writes names in dark
    # text, so they stay readable even if the label lands a few points off.
    shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    cards = []
    for cx in (APP_X, APPS_X):
        box = [(cx - 92) * s, (ICON_Y - 80) * s, (cx + 92) * s, (LABEL_Y + 24) * s]
        cards.append(box)
        sd.rounded_rectangle([box[0], box[1] + 6 * s, box[2], box[3] + 6 * s], radius=22 * s, fill=(0, 0, 0, 150))
    img = Image.alpha_composite(img.convert("RGBA"), shadow.filter(ImageFilter.GaussianBlur(10 * s))).convert("RGB")
    d = ImageDraw.Draw(img)
    for box in cards:
        # soft grey: calm on the dark window, still light enough for black names
        d.rounded_rectangle(box, radius=22 * s, fill=(168, 168, 178))
        d.rounded_rectangle(box, radius=22 * s, outline=(192, 192, 202), width=max(1, s))

    # Arrow between the icons
    for x in range(276 * s, 372 * s, 13 * s):
        d.rounded_rectangle([x, ICON_Y * s - 2 * s, x + 7 * s, ICON_Y * s + 2 * s], radius=2 * s, fill=(84, 84, 98))
    tip = 386 * s
    d.polygon([(tip, ICON_Y * s), (tip - 13 * s, ICON_Y * s - 8 * s), (tip - 13 * s, ICON_Y * s + 8 * s)], fill=(150, 150, 166))

    # Disk-map strip along the bottom: coloured columns, then empty ones
    cell, gap, rows = 8 * s, 4 * s, 3
    cols = (W - 48 * s) // (cell + gap)
    x0 = (W - cols * (cell + gap) + gap) // 2
    y0 = H - 30 * s - rows * (cell + gap)
    filled = cols * 2 // 5
    glow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    g = ImageDraw.Draw(glow)
    squares = []
    for col in range(cols):
        for row in range(rows):
            x, y = x0 + col * (cell + gap), y0 + row * (cell + gap)
            box = [x, y, x + cell, y + cell]
            if col < filled:
                c = PALETTE[min(col * len(PALETTE) // filled, len(PALETTE) - 1)]
                g.rounded_rectangle(box, radius=2 * s, fill=c + (100,))
                squares.append((box, c, None))
            else:
                squares.append((box, (22, 22, 27), (34, 34, 41)))
    img = Image.alpha_composite(img.convert("RGBA"), glow.filter(ImageFilter.GaussianBlur(5 * s))).convert("RGB")
    d = ImageDraw.Draw(img)
    for box, fill, outline in squares:
        d.rounded_rectangle(box, radius=2 * s, fill=fill, outline=outline)
    return img


base = sys.argv[1] if len(sys.argv) > 1 else "dmg-background"
draw(1).save(base + ".png")
draw(2).save(base + "@2x.png")
print("background written to", base + ".png", "and", base + "@2x.png")
