"""Tegner appens ikon (assets/AppTester.png + .ico). Kør kun, hvis ikonet skal laves om."""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

S = 2048
def lerp(a, b, t): return tuple(round(x + (y - x) * t) for x, y in zip(a, b))

bg = Image.new("RGB", (1, S))
for y in range(S):
    bg.putpixel((0, y), lerp((64, 170, 255), (0, 84, 230), y / S))
bg = bg.resize((S, S)).convert("RGBA")

# Telefon
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
phone = [624, 300, 1424, 1748]
ImageDraw.Draw(shadow).rounded_rectangle([phone[0], phone[1] + 50, phone[2], phone[3] + 50], 190, fill=(0, 20, 80, 150))
bg.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(60)))
d = ImageDraw.Draw(bg)
d.rounded_rectangle(phone, 190, fill=(255, 255, 255, 255))
d.rounded_rectangle([672, 348, 1376, 1700], 145, fill=(10, 18, 36, 255))
d.rounded_rectangle([904, 408, 1144, 476], 34, fill=(255, 255, 255, 235))

# Tryk med ringe
cx, cy = 1024, 1090
rings = Image.new("RGBA", (S, S), (0, 0, 0, 0))
r = ImageDraw.Draw(rings)
for radius, alpha in ((300, 70), (205, 130)):
    r.ellipse([cx - radius, cy - radius, cx + radius, cy + radius], fill=(48, 160, 255, alpha))
bg.alpha_composite(rings)
ImageDraw.Draw(bg).ellipse([cx - 112, cy - 112, cx + 112, cy + 112], fill=(255, 255, 255, 255))

mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([64, 64, S - 64, S - 64], 440, fill=255)
bg.putalpha(mask)
out = Path(__file__).parent.parent / "assets"
bg.resize((512, 512), Image.LANCZOS).save(out / "AppTester.png")
bg.resize((256, 256), Image.LANCZOS).save(out / "AppTester.ico", sizes=[(s, s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
