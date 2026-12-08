# Syphon WinUI desktop

Build and run this Windows x64 project from the repository root with the SDK pinned in `global.json`.

```powershell
.\.tools\dotnet\dotnet.exe build src/Syphon.WinUI/Syphon.WinUI.csproj -c Release
.\src\Syphon.WinUI\bin\Release\net10.0-windows10.0.19041.0\win-x64\Syphon.WinUI.exe
```

The WinUI entry point opens the existing download coordinator in `%LOCALAPPDATA%\Syphon.WinUI`. The separate store allows the WinUI and existing desktop builds to run side by side. The main window can queue, pause, and resume transfers. The always-on-top floating window reads the same coordinator and closes independently. Closing the main window hides it to the tray. Open Syphon restores the same window, and Exit Syphon confirms before disposing the tray and coordinator.

After building, run the lifecycle check on an interactive Windows desktop with Python available.

```powershell
.\scripts\test-winui-lifecycle.ps1
```

It opens both native windows, sends a Windows close request to the main window, verifies an exact loopback download while hidden, invokes the tray Open command, disposes the session, and reopens the coordinator to check persistence. The tray command is invoked through its menu item. Windows notification-area clicking and Explorer restart recovery are separate manual checks.

The [UI audit](../../docs/winui-live-ui-audit.md) records the behavior and regression cases for the full UI. This project validates the Windows lifecycle ahead of the Figma implementation.
