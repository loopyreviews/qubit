# dmgbuild layout for Qubit-macOS-arm64.dmg; scripts/bundle.sh runs it from the repo root.
# Positions are the icons' centres in points, matching the arrow drawn in dmg-background.png.
format = "UDZO"
filesystem = "APFS"
files = [defines.get("app", "target/Qubit.app")]
symlinks = {"Applications": "/Applications"}
hide_extensions = ["Qubit.app"]
icon = "assets/Qubit.icns"
# dmgbuild pairs dmg-background.png with dmg-background@2x.png into one TIFF for Retina screens.
background = "Packaging/dmg-background.png"
window_rect = ((200, 160), (640, 360))
default_view = "icon-view"
icon_size = 128
text_size = 12
icon_locations = {"Qubit.app": (170, 190), "Applications": (470, 190)}
