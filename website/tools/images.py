import sys
from PIL import Image

repo, out = sys.argv[1], sys.argv[2]
A = repo + "/assets/"

# Favicons from the app icon.
icon = Image.open(A + "qubit-icon.png").convert("RGBA")
icon.resize((180, 180), Image.LANCZOS).save(f"{out}/apple-touch-icon.png", optimize=True)
icon.resize((32, 32), Image.LANCZOS).save(f"{out}/favicon-32.png", optimize=True)
icon.resize((192, 192), Image.LANCZOS).save(f"{out}/icon-192.png", optimize=True)
icon.save(f"{out}/favicon.ico", sizes=[(16, 16), (32, 32), (48, 48)])
# Small icon for the page itself (hero / footer), 2x of 28px.
icon.resize((96, 96), Image.LANCZOS).save(f"{out}/icon-96.png", optimize=True)
# Small icon for the page itself (hero and download row).
icon.resize((192, 192), Image.LANCZOS).save(f"{out}/icon.webp", quality=90, method=6)
