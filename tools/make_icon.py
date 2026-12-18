from PIL import Image, ImageDraw, ImageFilter
import math

SIZE = 1024
SS = 2
S = SIZE * SS

def make_gradient():
    img = Image.new("RGBA", (S, S))
    px = img.load()
    top_left = (59, 130, 246)
    bottom_right = (29, 78, 216)
    for y in range(S):
        for x in range(S):
            t = (x / S * 0.35 + y / S * 0.65)
            r = int(top_left[0] + (bottom_right[0] - top_left[0]) * t)
            g = int(top_left[1] + (bottom_right[1] - top_left[1]) * t)
            b = int(top_left[2] + (bottom_right[2] - top_left[2]) * t)
            px[x, y] = (r, g, b, 255)
    return img

base = Image.new("RGBA", (S, S), (0, 0, 0, 0))
grad = make_gradient()
mask = Image.new("L", (S, S), 0)
md = ImageDraw.Draw(mask)
pad = 56 * SS
radius = 232 * SS
md.rounded_rectangle([pad, pad, S - pad, S - pad], radius=radius, fill=255)
base.paste(grad, (0, 0), mask)

# subtle top highlight + inner border
overlay = Image.new("RGBA", (S, S), (0, 0, 0, 0))
od = ImageDraw.Draw(overlay)
od.rounded_rectangle([pad + 10 * SS, pad + 10 * SS, S - pad - 10 * SS, S - pad - 10 * SS], radius=radius - 10 * SS, outline=(255, 255, 255, 52), width=4 * SS)
base = Image.alpha_composite(base, overlay)

draw = ImageDraw.Draw(base)
# soft shadow under the white frame lines
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sd = ImageDraw.Draw(shadow)

def corners(d, inset, length, stroke, color):
    left = inset
    right = S - inset
    top = inset
    bottom = S - inset
    r = 42 * SS
    for (cx, cy, dx, dy) in [
        (left, top, 1, 1),
        (right, top, -1, 1),
        (left, bottom, 1, -1),
        (right, bottom, -1, -1),
    ]:
        # horizontal arm
        x1 = cx + dx * r
        x2 = cx + dx * (r + length)
        y = cy
        d.line([(x1, y), (x2, y)], fill=color, width=stroke)
        # vertical arm
        x = cx
        y1 = cy + dy * r
        y2 = cy + dy * (r + length)
        d.line([(x, y1), (x, y2)], fill=color, width=stroke)
        # rounded corner: arc via small segments of circle center (cx+dx*r, cy+dy*r)
        ox, oy = cx + dx * r, cy + dy * r
        start = { (1, 1): 180, (-1, 1): 270, (1, -1): 90, (-1, -1): 0 }[(dx, dy)]
        bbox = [ox - r, oy - r, ox + r, oy + r]
        d.arc(bbox, start=start, end=start + 90, fill=color, width=stroke)

inset = 222 * SS
length = 178 * SS
stroke = 58 * SS
corners(sd, inset + 8 * SS, length, stroke, (0, 24, 80, 80))
shadow = shadow.filter(ImageFilter.GaussianBlur(16 * SS))
base = Image.alpha_composite(base, shadow)
draw = ImageDraw.Draw(base)
corners(draw, inset, length, stroke, (255, 255, 255, 255))
# round line caps manually
cap_r = stroke // 2
for (cx, cy, dx, dy) in [(inset, inset, 1, 1), (S - inset, inset, -1, 1), (inset, S - inset, 1, -1), (S - inset, S - inset, -1, -1)]:
    for (px, py) in [(cx + dx * (42 * SS + length), cy), (cx, cy + dy * (42 * SS + length))]:
        draw.ellipse([px - cap_r, py - cap_r, px + cap_r, py + cap_r], fill=(255, 255, 255, 255))

# red record dot with white ring
center = S // 2
ring_r = 118 * SS
dot_r = 76 * SS
# soft glow
glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
gd = ImageDraw.Draw(glow)
gd.ellipse([center - dot_r - 30 * SS, center - dot_r - 30 * SS, center + dot_r + 30 * SS, center + dot_r + 30 * SS], fill=(255, 70, 70, 95))
glow = glow.filter(ImageFilter.GaussianBlur(28 * SS))
base = Image.alpha_composite(base, glow)
draw = ImageDraw.Draw(base)
draw.ellipse([center - ring_r, center - ring_r, center + ring_r, center + ring_r], fill=(255, 255, 255, 245))
draw.ellipse([center - dot_r, center - dot_r, center + dot_r, center + dot_r], fill=(239, 68, 68, 255))
# highlight on dot
draw.ellipse([center - dot_r + 24 * SS, center - dot_r + 20 * SS, center - dot_r + 62 * SS, center - dot_r + 58 * SS], fill=(255, 255, 255, 90))

final = base.resize((SIZE, SIZE), Image.LANCZOS)
final.save("assets/app-icon.png")
sizes = [256, 128, 64, 48, 32, 24, 16]
final.save("assets/app.ico", format="ICO", sizes=[(s, s) for s in sizes])
print("saved assets/app.ico and assets/app-icon.png")
