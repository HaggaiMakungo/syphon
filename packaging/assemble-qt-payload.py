"""Assemble a Windows Qt payload for Syphon Setup diagnostics."""
import argparse
import hashlib
import json
from pathlib import Path
import zipfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("stage", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("--version", default="0.1.0-beta.20")
args = parser.parse_args()
stage = args.stage.resolve()
output = args.output.resolve()
if stage in output.parents:
    parser.error("Place the output outside the stage.")
required = ("app/Syphon.exe", "app/Bridge.exe", "app/qml.exe", "app/Main.qml",
            "app/platforms/qwindows.dll", "host/Syphon.NativeHost.exe",
            "extensions/manifest.json", "Uninstall.exe")
for name in required:
    if not (stage / name).is_file():
        parser.error(f"Missing staged file: {name}")

files = {}
with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED) as archive:
    for path in sorted(stage.rglob("*")):
        if path.is_symlink() or getattr(path, "is_junction", lambda: False)():
            raise ValueError(f"Linked stage entry: {path}")
        if not path.is_file():
            continue
        name = path.relative_to(stage).as_posix()
        if name in ("release-manifest.json", "host/host-settings.json", "host/com.syphon.downloads.json"):
            raise ValueError(f"Setup owns this file: {name}")
        digest = hashlib.sha256()
        length = 0
        with path.open("rb") as source, archive.open(name, "w", force_zip64=True) as target:
            while block := source.read(1024 * 1024):
                target.write(block)
                digest.update(block)
                length += len(block)
        files[name] = {"Length": length, "Sha256": digest.hexdigest()}
    archive.writestr("release-manifest.json", json.dumps({"Version": args.version, "Files": files}))
