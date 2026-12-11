# dmgbuild settings for the MaxSweep installer window.
# Positions match scripts/make-dmg-background.py (points, 660x420 window).
import os

app = defines.get("app", "dist/MaxSweep.app")  # noqa: F821 (provided by dmgbuild)
appname = os.path.basename(app)

format = "UDZO"  # compressed, read-only
filesystem = "HFS+"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = "dist/MaxSweep.app/Contents/Resources/AppIcon.icns"  # the mounted volume's icon

background = "assets/dmg-background.tiff"  # 1x + 2x, made by make-dmg.sh
window_rect = ((200, 160), (660, 448))      # 420 pt of content (the background) + 28 pt title bar
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
icon_size = 112
text_size = 13
icon_locations = {appname: (170, 196), "Applications": (490, 196)}
