"""Prepare the Syphon Qt native messaging host for Windows development."""
import argparse
import base64
import hashlib
import json
import sys
from pathlib import Path

root = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("host", type=Path, help="Built Syphon.NativeHost.exe")
parser.add_argument("--register", choices=("chrome", "edge"), help="Register for this Windows user")
parser.add_argument("--qml", type=Path, required=True, help="Absolute path to the Qt QML runner")
parser.add_argument("--dotnet", type=Path, help="Path to a repository-local dotnet executable")
args = parser.parse_args()
qml = args.qml.resolve()
if not qml.is_file() or (args.dotnet and not args.dotnet.is_file()):
    parser.error("Provide the path to an installed QML runner and, if needed, dotnet.")

host = args.host.resolve()
bridge = root / "Bridge/bin/Release/net10.0/Bridge.exe"
if not host.is_file() or not bridge.is_file():
    parser.error("Build the Qt bridge and native host first.")

extension = json.loads((root.parents[1] / "extensions/syphon/manifest.json").read_text(encoding="utf-8"))
digest = hashlib.sha256(base64.b64decode(extension["key"])).hexdigest()[:32]
extension_id = digest.translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop"))
origins = [f"chrome-extension://{extension_id}/"]
pipe = "Syphon.Qt." + hashlib.sha256(str(root).casefold().encode()).hexdigest()[:24]
name = "com.syphon.downloads"
manifest = host.parent / f"{name}.json"
settings = host.parent / "host-settings.json"
launcher_args = [str(root / "launch.py"), "--qml", str(qml), "--browser-pipe", pipe]
if args.dotnet:
    launcher_args += ["--dotnet", str(args.dotnet.resolve())]
outputs = {
    manifest: dict(name=name, description="Syphon Qt browser connection", path=str(host),
                   type="stdio", allowed_origins=origins),
    settings: dict(desktopPath=sys.executable, desktopArguments=launcher_args,
                   pipeServerPath=str(bridge), pipeName=pipe, allowedOrigins=origins,
                   **({"dotnetRoot": str(args.dotnet.resolve().parent)} if args.dotnet else {})),
}
for path, value in outputs.items():
    if path.exists() and json.loads(path.read_text(encoding="utf-8-sig")) != value:
        parser.error(f"{path} already contains a different configuration. Use a dedicated build folder.")

if args.register:
    import winreg

    vendor = {"chrome": r"Google\Chrome", "edge": r"Microsoft\Edge"}[args.register]
    key_path = rf"Software\{vendor}\NativeMessagingHosts\{name}"
    for hive in (winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE):
        for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
            try:
                with winreg.OpenKey(hive, key_path, access=winreg.KEY_READ | view) as key:
                    existing, _ = winreg.QueryValueEx(key, "")
            except FileNotFoundError:
                continue
            if not isinstance(existing, str) or Path(existing).resolve() != manifest:
                parser.error(f"{args.register} already has a Syphon connection. Its registration was preserved.")

for path, value in outputs.items():
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")

if args.register:
    with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, key_path, access=winreg.KEY_SET_VALUE | winreg.KEY_WOW64_32KEY) as key:
        winreg.SetValueEx(key, "", 0, winreg.REG_SZ, str(manifest))

print(f"Extension ID: {extension_id}")
print(f"Manifest: {manifest}")
print(f"Start Syphon with --browser-pipe {pipe}")
