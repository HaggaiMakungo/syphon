"""compare.py <reference.png> <out-dir> <label=shot.png>...: diff each OS capture against the Chromium reference."""
import os
import sys

from PIL import Image, ImageChops, ImageStat

W, H, INSET = 800, 540, 14  # the window corners show the desktop, so judge the interior
ref_path, out_dir, *pairs = sys.argv[1:]
os.makedirs(out_dir, exist_ok=True)
ref = Image.open(ref_path).convert("RGBA")
backdrop = Image.new("RGBA", ref.size, (18, 18, 21, 255))
ref = Image.alpha_composite(backdrop, ref).convert("RGB").resize((W, H), Image.LANCZOS)
box = (INSET, INSET, W - INSET, H - INSET)

rows = []
for pair in pairs:
    label, path = pair.split("=", 1)
    shot = Image.open(path).convert("RGB")
    native = shot.size
    shot = shot.resize((W, H), Image.LANCZOS)
    diff = ImageChops.difference(ref, shot)
    inner = diff.crop(box).convert("L")
    mae = ImageStat.Stat(inner).mean[0]
    hist = inner.histogram()
    over = sum(hist[33:]) / max(1, sum(hist)) * 100
    heat = diff.point(lambda v: min(255, v * 4))
    montage = Image.new("RGB", (W * 3 + 20, H), (40, 40, 44))
    for i, im in enumerate((ref, shot, heat)):
        montage.paste(im, (i * (W + 10), 0))
    montage.save(os.path.join(out_dir, f"montage-{label}.png"))
    rows.append((label, native, mae, over))

lines = ["| Platform | Native capture | Mean abs. difference (0-255) | Pixels off by more than 32 |", "|---|---|---|---|"]
lines += [f"| {l} | {n[0]}x{n[1]} | {m:.2f} | {o:.2f}% |" for l, n, m, o in rows]
text = "\n".join(lines)
print(text)
open(os.path.join(out_dir, "summary.md"), "w").write(text + "\n")
