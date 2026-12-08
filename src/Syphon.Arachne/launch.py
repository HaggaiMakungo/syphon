"""Launch the QML shell with a private coordinator process."""
import argparse
import os
from pathlib import Path
import secrets
import subprocess

root = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--qml", default="qml")
parser.add_argument("--dotnet", default="dotnet")
parser.add_argument("--data", type=Path, default=Path.home()/".syphon-arachne")
parser.add_argument("--browser-pipe", help="Optional Windows native host pipe name")
parser.add_argument("--background", action="store_true", help=argparse.SUPPRESS)
args = parser.parse_args()
token = secrets.token_hex(32)
bridge = root/"Bridge/bin/Release/net10.0/Bridge.dll"
environment = dict(os.environ, SYPHON_ARACHNE_TOKEN=token)
engine_command = [args.dotnet, bridge]
if args.browser_pipe:
    if os.name != "nt":
        parser.error("Browser integration currently requires Windows.")
    import ctypes
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    create_mutex = kernel.CreateMutexW
    create_mutex.argtypes = (ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR)
    create_mutex.restype = wintypes.HANDLE
    launch_mutex = create_mutex(None, False, "Local\\Syphon.Qt.Launch." + args.browser_pipe)
    if not launch_mutex:
        raise ctypes.WinError(ctypes.get_last_error())
    if ctypes.get_last_error() == 183:
        raise SystemExit(0)
    # The process owns this handle for its lifetime, including while hidden.
    environment["SYPHON_QT_BROWSER_PIPE"] = args.browser_pipe
    environment["DOTNET_ROOT"] = str(Path(args.dotnet).resolve().parent) if Path(args.dotnet).is_file() else environment.get("DOTNET_ROOT", "")
    engine_command = [bridge.with_suffix(".exe")]
with subprocess.Popen([*engine_command, args.data.resolve()], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, text=True,
                      env=environment) as engine:
    try:
        endpoint = engine.stdout.readline().strip()
        if not endpoint.startswith("http://127.0.0.1:"):
            raise SystemExit("The Syphon engine bridge could not start.")
        # The standalone runner treats bare arguments as additional QML files.
        qml_command = [args.qml, "-qwindowicon", root/"assets"/"syphon-app.ico", "-f", root/"Main.qml"]
        if args.background:
            qml_command += ["-I", "--syphon-background"]
        result = subprocess.run([*qml_command, "-I", endpoint, "-I", token])
    finally:
        engine.stdin.close()
        try:
            engine.wait(timeout=20)
        except subprocess.TimeoutExpired:
            engine.terminate()
    raise SystemExit(result.returncode)
