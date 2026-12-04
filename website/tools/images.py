import sys
from PIL import Image, ImageDraw

repo, out = sys.argv[1], sys.argv[2]
A = repo + "/assets/"

def rounded_mask(size, r, ss=4):
    w, h = size
    m = Image.new("L", (w * ss, h * ss), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, w * ss - 1, h * ss - 1), r * ss, fill=255)
    return m.resize(size, Image.LANCZOS)

# App pane cropped from the right half of the README banners.
box = (1398, 24, 2376, 1236)
for mode in ("light", "dark"):
    im = Image.open(A + f"banner-{mode}.png").convert("RGB").crop(box)
    rgba = im.convert("RGBA")
    rgba.putalpha(rounded_mask(im.size, 40))
    rgba.save(f"{out}/app-{mode}.png")
    rgba.save(f"{out}/app-{mode}.avif", quality=62, speed=4)

# Open Graph / Twitter card image (1200x630).
og = Image.open(A + "banner-light.png").convert("RGB").resize((1200, 630), Image.LANCZOS)
og.save(f"{out}/og.jpg", quality=86, optimize=True, progressive=True)

# Favicons from the app icon.
icon = Image.open(A + "qubit-icon.png").convert("RGBA")
icon.resize((180, 180), Image.LANCZOS).save(f"{out}/apple-touch-icon.png", optimize=True)
icon.resize((32, 32), Image.LANCZOS).save(f"{out}/favicon-32.png", optimize=True)
icon.resize((192, 192), Image.LANCZOS).save(f"{out}/icon-192.png", optimize=True)
icon.save(f"{out}/favicon.ico", sizes=[(16, 16), (32, 32), (48, 48)])
# Small icon for the page itself (hero / footer), 2x of 28px.
icon.resize((96, 96), Image.LANCZOS).save(f"{out}/icon-96.png", optimize=True)
