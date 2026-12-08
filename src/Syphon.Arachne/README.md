# Syphon Qt desktop app

Run the Qt Quick shell with the QML runner from Qt 6.8 or later.

```powershell
& 'C:/Qt/6.8.3/msvc2022_64/bin/qml.exe' src/Syphon.Arachne/Main.qml
```

Main.qml contains the desktop window and navigation. WeaveWell, WeaveButton and WeaveScrollBar provide the shared controls. The approved Weave preview and Arachne development handoff under design define their appearance.

Build and launch with the Syphon download engine using the .NET 10 SDK and Python.

```powershell
dotnet build src/Syphon.Arachne/Bridge/Bridge.csproj -c Release
python src/Syphon.Arachne/launch.py --qml 'C:/Qt/6.8.3/msvc2022_64/bin/qml.exe'
```

The Downloads page shows live transfers and supports adding, pausing and resuming downloads. The launcher starts a private engine process and stores Syphon's Qt download history under `~/.syphon-arachne` by default. Launching Main.qml directly opens a disconnected shell. Where a system tray is available, closing the window hides it and keeps downloads running. Use Show Syphon to restore it or Quit to exit.

Direct browser downloads with Download options are available on Windows with development configuration. After building the Qt bridge, build the native host into its own directory and generate its configuration.

```powershell
dotnet build src/Syphon.NativeHost -c Release -o artifacts/syphon-qt-host
python src/Syphon.Arachne/configure_browser.py artifacts/syphon-qt-host/Syphon.NativeHost.exe --qml C:/Qt/6.8.3/msvc2022_64/bin/qml.exe
```

Add `--register chrome` or `--register edge` to the configuration command to register it for the current Windows user. The script preserves an existing Syphon registration that points elsewhere. Load the existing `extensions/syphon` extension. The native host can launch Syphon on demand. To start Syphon manually with browser integration, pass the printed `--browser-pipe` option to the launcher. If using a repository-local .NET SDK, pass its executable via `--dotnet` when generating the configuration and make the runtime available to the browser process through `DOTNET_ROOT`. Use a fresh host output folder if an older configuration is already present. Installer registration and browser media or sign-in requests are pending.

Chivo and Zalando Sans Expanded are bundled with their accompanying Open Font License files. The SVG controls are based on the approved preview, with an additional restore icon for maximized windows.
