#requires -Version 5.1
<#
.SYNOPSIS
    Verifies a built Syphon Windows installer and an existing installation.
.DESCRIPTION
    Checks the installer checksum, binary versions, installed file manifest, registry and shortcut entries,
    bundled tool executables, native messaging host, and starts Syphon briefly on temporary data while leaving
    the existing installation and user data unchanged.
.PARAMETER InstallerDir
    Folder containing Syphon-Setup-*.exe and build-manifest.json.
.PARAMETER InstallDir
    Folder where Syphon is installed.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$InstallerDir,
    [Parameter(Mandatory)][string]$InstallDir
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$script:Failures = 0

function Report-Check {
    param([string]$Name, [bool]$Ok, [string]$Detail)
    $tag = if ($Ok) { 'PASS' } else { $script:Failures++; 'FAIL' }
    Write-Host ("{0} [{1}] {2}" -f $tag, $Name, $Detail)
}

function Invoke-HostPing {
    param(
        [Parameter(Mandatory)][string]$HostExe,
        [Parameter(Mandatory)][string]$Origin
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $HostExe
    $psi.Arguments = $Origin
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true

    $proc = [System.Diagnostics.Process]::Start($psi)
    try {
        $reqJson = '{"version":1,"action":"ping","requestId":"11111111-1111-1111-1111-111111111111"}'
        $payload = [System.Text.Encoding]::UTF8.GetBytes($reqJson)
        $lenBytes = [BitConverter]::GetBytes([uint32]$payload.Length)
        $inStream = $proc.StandardInput.BaseStream
        $inStream.Write($lenBytes, 0, 4)
        $inStream.Write($payload, 0, $payload.Length)
        $inStream.Flush()
        $inStream.Close()

        $outStream = $proc.StandardOutput.BaseStream
        $hdr = New-Object byte[] 4
        $readHdr = 0
        while ($readHdr -lt 4) {
            $n = $outStream.Read($hdr, $readHdr, 4 - $readHdr)
            if ($n -le 0) { throw "EOF waiting for native host reply length header." }
            $readHdr += $n
        }
        $respLen = [BitConverter]::ToUInt32($hdr, 0)
        if ($respLen -eq 0 -or $respLen -gt 65536) { throw "Invalid native host reply length: $respLen" }
        $buf = New-Object byte[] $respLen
        $readBody = 0
        while ($readBody -lt $respLen) {
            $n = $outStream.Read($buf, $readBody, $respLen - $readBody)
            if ($n -le 0) { throw "EOF reading native host reply body." }
            $readBody += $n
        }
        if (-not $proc.WaitForExit(5000)) { $proc.Kill() }
        $replyText = [System.Text.Encoding]::UTF8.GetString($buf)
        $reply = $replyText | ConvertFrom-Json
        return $reply
    } finally {
        if (-not $proc.HasExited) { try { $proc.Kill() } catch {} }
        $proc.Dispose()
    }
}

function Get-ShortcutTarget {
    param([string]$LnkPath)
    $sh = New-Object -ComObject WScript.Shell
    try {
        return $sh.CreateShortcut($LnkPath).TargetPath
    } finally {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($sh)
    }
}

$resolvedInstallerDir = (Resolve-Path -LiteralPath $InstallerDir).Path
$resolvedInstallDir = (Resolve-Path -LiteralPath $InstallDir).Path.TrimEnd('\')
$manifestPath = Join-Path $resolvedInstallerDir 'build-manifest.json'
if (-not (Test-Path -LiteralPath $manifestPath)) {
    Report-Check -Name 'installer' -Ok $false -Detail "Missing build-manifest.json in $resolvedInstallerDir"
    exit 1
}
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$ver = [string]$manifest.version

# 1. Installer checksum
$installerExe = Join-Path $resolvedInstallerDir ([string]$manifest.installer.file)
if (-not (Test-Path -LiteralPath $installerExe)) {
    Report-Check -Name 'installer-checksum' -Ok $false -Detail "Missing installer executable $installerExe"
} else {
    $it = Get-Item -LiteralPath $installerExe
    $sha = (Get-FileHash -LiteralPath $installerExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $ok = ($it.Length -eq $manifest.installer.bytes) -and ($sha -eq $manifest.installer.sha256)
    Report-Check -Name 'installer-checksum' -Ok $ok -Detail "file=$($manifest.installer.file) bytes=$($it.Length) sha256=$sha"
}

# 2. Version details of our programs
$verTargets = @(
    @{ label = 'setup-exe'; path = $installerExe },
    @{ label = 'app-exe'; path = (Join-Path $resolvedInstallDir 'syphon.exe') },
    @{ label = 'host-exe'; path = (Join-Path $resolvedInstallDir 'host\syphon-host.exe') }
)
foreach ($vt in $verTargets) {
    if (-not (Test-Path -LiteralPath $vt.path)) {
        Report-Check -Name ("version-" + $vt.label) -Ok $false -Detail "Missing $($vt.path)"
    } else {
        $vi = (Get-Item -LiteralPath $vt.path).VersionInfo
        $ok = ($vi.ProductName -eq 'Syphon') -and ($vi.CompanyName -eq 'Syphon contributors') -and ($vi.ProductVersion -eq $ver)
        Report-Check -Name ("version-" + $vt.label) -Ok $ok -Detail "Product='$($vi.ProductName)' ProductVersion='$($vi.ProductVersion)' FileVersion='$($vi.FileVersion)'"
    }
}

# 3. Every installed file against manifest
$missing = 0; $mismatch = 0; $firstProblem = ''
foreach ($mf in $manifest.installedFiles) {
    $fp = Join-Path $resolvedInstallDir ($mf.path -replace '/', '\')
    if (-not (Test-Path -LiteralPath $fp)) {
        $missing++
        if (-not $firstProblem) { $firstProblem = "missing $($mf.path)" }
        continue
    }
    $fi = Get-Item -LiteralPath $fp
    $fh = (Get-FileHash -LiteralPath $fp -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($fi.Length -ne $mf.size -or $fh -ne $mf.sha256) {
        $mismatch++
        if (-not $firstProblem) { $firstProblem = "mismatch $($mf.path) (got $($fi.Length)B/$fh, want $($mf.size)B/$($mf.sha256))" }
    }
}
$filesOk = ($missing -eq 0 -and $mismatch -eq 0)
$filesDetail = if ($filesOk) { "matched=$($manifest.installedFiles.Count) missing=0 mismatch=0" } else { "checked=$($manifest.installedFiles.Count) missing=$missing mismatch=$mismatch first=$firstProblem" }
Report-Check -Name 'installed-files' -Ok $filesOk -Detail $filesDetail

# 4. Uninstall entry, shortcuts, and browser entries
$uninst = @(
    (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Syphon' -ErrorAction SilentlyContinue),
    (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Syphon' -ErrorAction SilentlyContinue)
) | Where-Object { $_ -and ([string]$_.InstallLocation).Trim('"') -eq $resolvedInstallDir } | Select-Object -First 1
Report-Check -Name 'uninstall-entry' -Ok ([bool]$uninst) -Detail $(if ($uninst) { "DisplayVersion=$($uninst.DisplayVersion) InstallLocation=$($uninst.InstallLocation)" } else { "No Uninstall\Syphon entry pointing to $resolvedInstallDir" })

$syTarget = Join-Path $resolvedInstallDir 'syphon.exe'
$deskPaths = @((Join-Path ([Environment]::GetFolderPath('Desktop')) 'Syphon.lnk'), "$env:PUBLIC\Desktop\Syphon.lnk")
$smPaths = @((Join-Path ([Environment]::GetFolderPath('Programs')) 'Syphon.lnk'), "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Syphon.lnk")
$deskMatch = $deskPaths | Where-Object { (Test-Path -LiteralPath $_) -and (Get-ShortcutTarget $_) -eq $syTarget } | Select-Object -First 1
$smMatch = $smPaths | Where-Object { (Test-Path -LiteralPath $_) -and (Get-ShortcutTarget $_) -eq $syTarget } | Select-Object -First 1
Report-Check -Name 'shortcuts' -Ok ([bool]$deskMatch -and [bool]$smMatch) -Detail "desktop=$([bool]$deskMatch) startMenu=$([bool]$smMatch)"

$nmhExpected = Join-Path $resolvedInstallDir 'host\com.syphon.downloads.json'
$hostTarget = Join-Path $resolvedInstallDir 'host\syphon-host.exe'
$chromeReg = @(
    (Get-ItemProperty 'HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.syphon.downloads' -ErrorAction SilentlyContinue),
    (Get-ItemProperty 'HKLM:\SOFTWARE\Google\Chrome\NativeMessagingHosts\com.syphon.downloads' -ErrorAction SilentlyContinue)
) | Where-Object { $_ -and $_.'(default)' -eq $nmhExpected } | Select-Object -First 1
$edgeReg = @(
    (Get-ItemProperty 'HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\com.syphon.downloads' -ErrorAction SilentlyContinue),
    (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Edge\NativeMessagingHosts\com.syphon.downloads' -ErrorAction SilentlyContinue)
) | Where-Object { $_ -and $_.'(default)' -eq $nmhExpected } | Select-Object -First 1
$nmhJsonOk = $false
if (Test-Path -LiteralPath $nmhExpected) {
    $nmhJson = Get-Content -LiteralPath $nmhExpected -Raw | ConvertFrom-Json
    $nmhJsonOk = ($nmhJson.name -eq 'com.syphon.downloads') -and ($nmhJson.path -eq $hostTarget)
}
Report-Check -Name 'browser-entries' -Ok ([bool]$chromeReg -and [bool]$edgeReg -and $nmhJsonOk) -Detail "chromeReg=$([bool]$chromeReg) edgeReg=$([bool]$edgeReg) manifestValid=$nmhJsonOk"

# 5. Tool executables start and report version
$tools = @(
    @{ name = 'ffmpeg'; exe = 'ffmpeg.exe'; args = @('-version') },
    @{ name = 'ffprobe'; exe = 'ffprobe.exe'; args = @('-version') },
    @{ name = 'yt-dlp'; exe = 'yt-dlp.exe'; args = @('--version') },
    @{ name = 'node'; exe = 'node.exe'; args = @('--version') }
)
foreach ($t in $tools) {
    $tp = Join-Path $resolvedInstallDir ("tools\" + $t.exe)
    if (-not (Test-Path -LiteralPath $tp)) {
        Report-Check -Name ("tool-" + $t.name) -Ok $false -Detail "Missing $tp"
    } else {
        try {
            $ec = 0
            $out = @(& {
                $ErrorActionPreference = 'Continue'
                & $tp @($t.args) 2>&1
            })
            $ec = $LASTEXITCODE
            $first = if ($out.Count -gt 0) { ([string]$out[0]).Trim() } else { '' }
            Report-Check -Name ("tool-" + $t.name) -Ok ($ec -eq 0 -and -not [string]::IsNullOrWhiteSpace($first)) -Detail "exit=$ec $first"
        } catch {
            Report-Check -Name ("tool-" + $t.name) -Ok $false -Detail "error=$($_.Exception.Message)"
        }
    }
}

# 6. Syphon starts briefly on throwaway data, shows its list, native host answers ping, and a second start leaves one process
$hostExe = Join-Path $resolvedInstallDir 'host\syphon-host.exe'
$allowedOrigin = if ($nmhJson -and $nmhJson.allowed_origins -and $nmhJson.allowed_origins.Count -gt 0) { [string]$nmhJson.allowed_origins[0] } else { 'chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/' }
$existing = @(Get-Process -Name 'syphon' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $syTarget })
if ($existing.Count -gt 0) {
    Report-Check -Name 'native-host' -Ok $false -Detail "Skipped cleanly because Syphon is already running (pid=$($existing[0].Id))"
    Report-Check -Name 'app-launch-and-single-instance' -Ok $false -Detail "Syphon from $resolvedInstallDir is already running (pid=$($existing[0].Id)); close it before running this test"
} elseif (-not (Test-Path -LiteralPath $syTarget)) {
    Report-Check -Name 'native-host' -Ok $false -Detail "Missing $syTarget"
    Report-Check -Name 'app-launch-and-single-instance' -Ok $false -Detail "Missing $syTarget"
} else {
    $tmpRunDir = Join-Path $env:TEMP ("syphon-smoke-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $tmpData = Join-Path $tmpRunDir 'data'
    $tmpDownloads = Join-Path $tmpRunDir 'downloads'
    $tmpWebView = Join-Path $tmpRunDir 'webview'
    New-Item -ItemType Directory -Force -Path $tmpData, $tmpDownloads, $tmpWebView | Out-Null
    # Closing asks what to do until that is chosen.
    [IO.File]::WriteAllText((Join-Path $tmpData 'settings.json'), '{"CloseAction":"quit"}')

    $prevEnv = @{
        SYPHON_DATA               = $env:SYPHON_DATA
        SYPHON_DOWNLOADS          = $env:SYPHON_DOWNLOADS
        WEBVIEW2_USER_DATA_FOLDER = $env:WEBVIEW2_USER_DATA_FOLDER
    }
    $p1 = $null
    $p2 = $null
    try {
        # Leave SYPHON_BROWSER_PIPE unset so syphon-host.exe connects over the normal pipe.
        $env:SYPHON_DATA = $tmpData
        $env:SYPHON_DOWNLOADS = $tmpDownloads
        $env:WEBVIEW2_USER_DATA_FOLDER = $tmpWebView

        $root = [System.Windows.Automation.AutomationElement]::RootElement
        $listCond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem)
        $emptyCond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, 'No downloads yet')
        $closeCond = New-Object System.Windows.Automation.AndCondition(
            (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)),
            (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, 'Close'))
        )

        $sw = [Diagnostics.Stopwatch]::StartNew()
        $p1 = Start-Process -FilePath $syTarget -PassThru
        $syWin = $null
        $listMs = $null
        $dl = (Get-Date).AddSeconds(25)
        while ((Get-Date) -lt $dl) {
            if (-not $syWin) {
                foreach ($w in $root.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)) {
                    if ($w.Current.Name -eq 'Syphon' -and $w.Current.ProcessId -eq $p1.Id) { $syWin = $w; break }
                }
            }
            if ($syWin) {
                try {
                    if ($syWin.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $listCond) -or
                        $syWin.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $emptyCond)) {
                        $listMs = [int]$sw.ElapsedMilliseconds
                        break
                    }
                } catch {}
            }
            Start-Sleep -Milliseconds 40
        }

        if (-not (Test-Path -LiteralPath $hostExe)) {
            Report-Check -Name 'native-host' -Ok $false -Detail "Missing $hostExe"
        } else {
            try {
                $reply = Invoke-HostPing -HostExe $hostExe -Origin $allowedOrigin
                $okHost = ($reply.requestId -eq '11111111-1111-1111-1111-111111111111') -and ($reply.status -in @('ready', 'accepted'))
                Report-Check -Name 'native-host' -Ok $okHost -Detail "status=$($reply.status) requestId=$($reply.requestId)"
            } catch {
                Report-Check -Name 'native-host' -Ok $false -Detail "error=$($_.Exception.Message)"
            }
        }

        $p2 = Start-Process -FilePath $syTarget -PassThru
        Start-Sleep -Seconds 2
        $running = @(Get-Process -Name 'syphon' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $syTarget })
        $singleOk = ($running.Count -eq 1 -and $running[0].Id -eq $p1.Id)

        if ($syWin) {
            try {
                $cb = $syWin.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $closeCond)
                $inv = $null
                if ($cb -and $cb.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$inv)) { $inv.Invoke() }
            } catch {}
        }
        $exitDl = (Get-Date).AddSeconds(8)
        while ((Get-Date) -lt $exitDl) {
            if ($p1.HasExited) { break }
            Start-Sleep -Milliseconds 200
        }

        $okApp = ($null -ne $listMs) -and $singleOk
        Report-Check -Name 'app-launch-and-single-instance' -Ok $okApp -Detail "listTimeMs=$listMs singleProcessCount=$($running.Count)"
    } finally {
        if ($p2 -and -not $p2.HasExited) { try { Stop-Process -Id $p2.Id -Force -ErrorAction SilentlyContinue } catch {} }
        if ($p1 -and -not $p1.HasExited) {
            try { Stop-Process -Id $p1.Id -Force -ErrorAction SilentlyContinue } catch {}
            try { [void]$p1.WaitForExit(3000) } catch {}
        }
        foreach ($kv in $prevEnv.GetEnumerator()) {
            if ($null -eq $kv.Value) { Remove-Item -Path ("Env:" + $kv.Key) -ErrorAction SilentlyContinue }
            else { Set-Item -Path ("Env:" + $kv.Key) -Value $kv.Value }
        }
        for ($i = 0; $i -lt 10; $i++) {
            try {
                if (Test-Path -LiteralPath $tmpRunDir) { Remove-Item -LiteralPath $tmpRunDir -Recurse -Force -ErrorAction Stop }
                break
            } catch { Start-Sleep -Milliseconds 300 }
        }
    }
}

if ($script:Failures -gt 0) {
    exit 1
}
exit 0
