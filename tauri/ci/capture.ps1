# capture.ps1 <app.exe> <out-dir>: run the app in demo mode and screenshot its window (Windows).
param([string]$Exe, [string]$Out)
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System.Runtime.InteropServices;
public class Dpi { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }
"@
[void][Dpi]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out | Out-Null
$geo = Join-Path $Out "geometry.json"; Remove-Item $geo -ErrorAction SilentlyContinue
$env:SYPHON_DEMO = "1"; $env:SYPHON_DEMO_GEOMETRY = $geo
$p = Start-Process $Exe -PassThru
$sw = [Diagnostics.Stopwatch]::StartNew()
while (-not (Test-Path $geo) -and $sw.Elapsed.TotalSeconds -lt 30) { Start-Sleep -Milliseconds 250 }
if (-not (Test-Path $geo)) { Write-Error "The app never reported its window geometry."; $p | Stop-Process -Force; exit 1 }
Start-Sleep -Milliseconds 1500
$g = Get-Content $geo | ConvertFrom-Json
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$full = New-Object System.Drawing.Bitmap($screen.Width, $screen.Height)
[System.Drawing.Graphics]::FromImage($full).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $full.Size)
$full.Save((Join-Path $Out "full.png"))
$rect = New-Object System.Drawing.Rectangle([Math]::Max(0, $g.x), [Math]::Max(0, $g.y), $g.w, $g.h)
$full.Clone($rect, $full.PixelFormat).Save((Join-Path $Out "shot.png"))
$p | Stop-Process -Force
"captured $($g.w)x$($g.h) at $($g.x),$($g.y) scale $($g.scale)"
