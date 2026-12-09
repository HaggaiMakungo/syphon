"""crop.py full.png geometry.json out.png: cut the app window out of a full-screen capture."""
import json
import sys

from PIL import Image

full, geometry, out = sys.argv[1:4]
g = json.load(open(geometry))
image = Image.open(full).convert("RGB")
x, y, w, h = g["x"], g["y"], g["w"], g["h"]
box = (max(0, x), max(0, y), min(image.width, x + w), min(image.height, y + h))
if box[2] - box[0] < 100 or box[3] - box[1] < 100:
    sys.exit(f"window box {box} is outside the {image.size} capture")
image.crop(box).save(out)
print(f"cropped {box} from {image.size} (scale {g.get('scale')})")
