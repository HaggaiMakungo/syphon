#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [string]$DependencyRoot,
    [string]$TargetDir,
    [string]$InstalledFilesJson,
    [switch]$Sign
)
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$tauriRoot = Join-Path $repoRoot 'tauri'
$srcTauri = Join-Path $tauriRoot 'src-tauri'
$conf = Get-Content -LiteralPath (Join-Path $srcTauri 'tauri.conf.json') -Raw | ConvertFrom-Json
$version = $conf.version

$explicitDependencyRoot = $PSBoundParameters.ContainsKey('DependencyRoot')
if (-not $OutputDirectory) {
    $OutputDirectory = Join-Path $repoRoot "artifacts\tauri-installer-$version"
}
if (-not $DependencyRoot) {
    $DependencyRoot = Join-Path $repoRoot '.tools\release-deps\win-x64'
}
if (-not $TargetDir) {
    # Not in TEMP: cleaners delete old-dated files there, even during a build.
    $TargetDir = Join-Path $env:LOCALAPPDATA 'syphon-build'
}
if (-not $InstalledFilesJson) {
    $InstalledFilesJson = Join-Path $TargetDir 'installed-files.json'
}
New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

# Compute extension ID from extensions/syphon/manifest.json key and write NSIS define.
$manifest = Get-Content -LiteralPath (Join-Path $repoRoot 'extensions\syphon\manifest.json') -Raw | ConvertFrom-Json
$sha = [System.Security.Cryptography.SHA256]::Create()
try {
    $hash = $sha.ComputeHash([Convert]::FromBase64String($manifest.key))
} finally {
    $sha.Dispose()
}
$extId = -join ($hash[0..15] | ForEach-Object { [char](97 + ($_ -shr 4)); [char](97 + ($_ -band 15)) })
$hooksPath = Join-Path $srcTauri 'windows\hooks.nsh'
$hooksText = [IO.File]::ReadAllText($hooksPath)
$updatedHooks = [regex]::Replace($hooksText, '!define SYPHON_EXTENSION_ID "[^"]+"', "!define SYPHON_EXTENSION_ID `"$extId`"")
if ($updatedHooks -ne $hooksText) {
    [IO.File]::WriteAllText($hooksPath, $updatedHooks, (New-Object System.Text.UTF8Encoding($false)))
}

# Build Rust native messaging host and stage payload/host.
$cargoDir = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path -LiteralPath $cargoDir) {
    $env:PATH = "$cargoDir;$env:PATH"
}
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_TARGET_DIR = $TargetDir

function Assert-BinaryVersionInfo {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$ExpectedVersion
    )
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Missing binary for version check: '$Path'."
    }
    $vi = (Get-Item -LiteralPath $Path).VersionInfo
    if ($vi.ProductName -ne 'Syphon' -or $vi.ProductVersion -ne $ExpectedVersion -or $vi.CompanyName -ne 'Syphon contributors') {
        throw "VersionInfo mismatch for '$Path': ProductName='$($vi.ProductName)', ProductVersion='$($vi.ProductVersion)', CompanyName='$($vi.CompanyName)' (expected 'Syphon', '$ExpectedVersion', 'Syphon contributors')."
    }
}

function Get-PeImportedDlls {
    param([Parameter(Mandatory)][string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) {
        throw "Not a valid PE file: '$Path'."
    }
    $peOff = [BitConverter]::ToInt32($bytes, 0x3C)
    if ($peOff -lt 0 -or ($peOff + 24) -gt $bytes.Length -or [BitConverter]::ToUInt32($bytes, $peOff) -ne 0x00004550) {
        throw "Missing PE signature in '$Path'."
    }
    $numSec = [BitConverter]::ToUInt16($bytes, $peOff + 6)
    $optSize = [BitConverter]::ToUInt16($bytes, $peOff + 20)
    $optOff = $peOff + 24
    $magic = [BitConverter]::ToUInt16($bytes, $optOff)
    $ddOff = switch ($magic) {
        0x10B { $optOff + 96 }
        0x20B { $optOff + 112 }
        default { throw "Unsupported PE optional header magic (0x$($magic.ToString('x'))) in '$Path'." }
    }
    $ddCount = [BitConverter]::ToUInt32($bytes, $ddOff - 4)
    $secOff = $optOff + $optSize
    $rvaToOff = {
        param([uint32]$rva)
        for ($i = 0; $i -lt $numSec; $i++) {
            $s = $secOff + ($i * 40)
            $vSize = [BitConverter]::ToUInt32($bytes, $s + 8)
            $vAddr = [BitConverter]::ToUInt32($bytes, $s + 12)
            $rSize = [BitConverter]::ToUInt32($bytes, $s + 16)
            $rPtr = [BitConverter]::ToUInt32($bytes, $s + 20)
            $span = [Math]::Max($vSize, $rSize)
            if ($rva -ge $vAddr -and $rva -lt ($vAddr + $span)) {
                return [int]($rPtr + ($rva - $vAddr))
            }
        }
        return -1
    }
    $readCStr = {
        param([int]$off)
        if ($off -lt 0 -or $off -ge $bytes.Length) { return '' }
        $end = $off
        while ($end -lt $bytes.Length -and $bytes[$end] -ne 0) { $end++ }
        return [System.Text.Encoding]::ASCII.GetString($bytes, $off, $end - $off)
    }

    $dlls = New-Object 'System.Collections.Generic.List[string]'
    if ($ddCount -gt 1) {
        $impRva = [BitConverter]::ToUInt32($bytes, $ddOff + 8)
        if ($impRva -ne 0) {
            $impOff = & $rvaToOff $impRva
            if ($impOff -ge 0) {
                for ($i = 0; ($impOff + $i * 20 + 20) -le $bytes.Length; $i++) {
                    $nameRva = [BitConverter]::ToUInt32($bytes, $impOff + ($i * 20) + 12)
                    if ($nameRva -eq 0) { break }
                    $dlls.Add((& $readCStr (& $rvaToOff $nameRva)))
                }
            }
        }
    }
    if ($ddCount -gt 13) {
        $delayRva = [BitConverter]::ToUInt32($bytes, $ddOff + (13 * 8))
        if ($delayRva -ne 0) {
            $delayOff = & $rvaToOff $delayRva
            if ($delayOff -ge 0) {
                for ($i = 0; ($delayOff + $i * 32 + 32) -le $bytes.Length; $i++) {
                    $nameRva = [BitConverter]::ToUInt32($bytes, $delayOff + ($i * 32) + 4)
                    if ($nameRva -eq 0) { break }
                    $dlls.Add((& $readCStr (& $rvaToOff $nameRva)))
                }
            }
        }
    }
    return @($dlls | Select-Object -Unique)
}

function Assert-NoDynamicVcRuntime {
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Missing binary for runtime import check: '$Path'."
    }
    $forbidden = @(Get-PeImportedDlls -Path $Path | Where-Object { $_ -match '^(?i)(vcruntime|msvcp).*\.dll$' })
    if ($forbidden.Count -gt 0) {
        throw "Binary '$Path' dynamically imports Visual C++ runtime DLL(s): $($forbidden -join ', ')."
    }
}

Write-Host "Building syphon-host (release, offline, locked)..."
& cargo build --offline --locked --release --manifest-path (Join-Path $tauriRoot 'host\Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'syphon-host release build failed.' }

$payloadHost = Join-Path $srcTauri 'payload\host'
if (Test-Path -LiteralPath $payloadHost) { Remove-Item -LiteralPath $payloadHost -Recurse -Force }
New-Item -ItemType Directory -Force -Path $payloadHost | Out-Null
Copy-Item -LiteralPath (Join-Path $TargetDir 'release\syphon-host.exe') -Destination (Join-Path $payloadHost 'syphon-host.exe') -Force

# Build the setup app. The copy staged here has no package inside: installed, it is the uninstaller.
$setupRoot = Join-Path $tauriRoot 'setup'
$setupVersion = (Get-Content -LiteralPath (Join-Path $setupRoot 'tauri.conf.json') -Raw | ConvertFrom-Json).version
if ($setupVersion -ne $version) { throw "Syphon is $version but its setup app is $setupVersion." }
Write-Host "Building Syphon Setup (release, offline, locked)..."
& cargo build --offline --locked --release --bins --example pack --manifest-path (Join-Path $setupRoot 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'Syphon Setup release build failed.' }
$setupExe = Join-Path $TargetDir 'release\syphon-setup.exe'
$payloadSetup = Join-Path $srcTauri 'payload\setup'
if (Test-Path -LiteralPath $payloadSetup) { Remove-Item -LiteralPath $payloadSetup -Recurse -Force }
New-Item -ItemType Directory -Force -Path $payloadSetup | Out-Null
Copy-Item -LiteralPath $setupExe -Destination (Join-Path $payloadSetup 'Syphon Setup.exe') -Force

# Stage browser extension into payload/extensions.
$payloadExt = Join-Path $srcTauri 'payload\extensions'
if (Test-Path -LiteralPath $payloadExt) { Remove-Item -LiteralPath $payloadExt -Recurse -Force }
New-Item -ItemType Directory -Force -Path $payloadExt | Out-Null
Copy-Item -Path (Join-Path $repoRoot 'extensions\syphon\*') -Destination $payloadExt -Recurse -Force

# Stage media tools into payload/tools (require every tool from DependencyRoot when explicitly given).
$payloadTools = Join-Path $srcTauri 'payload\tools'
$fullDependencyRoot = [IO.Path]::GetFullPath($DependencyRoot).TrimEnd('\', '/')
$fullPayloadTools = [IO.Path]::GetFullPath($payloadTools).TrimEnd('\', '/')
if ($fullDependencyRoot -ieq $fullPayloadTools) {
    throw "DependencyRoot cannot be '$payloadTools' because payload\tools is staged from it."
}
$requiredTools = @('ffmpeg.exe', 'ffprobe.exe', 'yt-dlp.exe', 'node.exe')
if ($explicitDependencyRoot) {
    foreach ($tool in $requiredTools) {
        $src = Join-Path $DependencyRoot $tool
        if (-not (Test-Path -LiteralPath $src)) {
            throw "Missing required media tool '$tool' in specified DependencyRoot '$DependencyRoot'."
        }
    }
    if (Test-Path -LiteralPath $payloadTools) {
        Remove-Item -LiteralPath $payloadTools -Recurse -Force
    }
}
New-Item -ItemType Directory -Force -Path $payloadTools | Out-Null
foreach ($tool in $requiredTools) {
    $src = Join-Path $DependencyRoot $tool
    $dst = Join-Path $payloadTools $tool
    if ($explicitDependencyRoot) {
        Copy-Item -LiteralPath $src -Destination $dst -Force
    } else {
        if (Test-Path -LiteralPath $src) {
            Copy-Item -LiteralPath $src -Destination $dst -Force
        }
        if (-not (Test-Path -LiteralPath $dst)) {
            throw "Missing required media tool '$tool' in '$DependencyRoot' or '$payloadTools'."
        }
    }
}
$ffmpegNotices = @{
    'FFmpeg-GPLv3.txt'            = (Join-Path $repoRoot 'packaging\licenses\ffmpeg-source-build\ffmpeg-COPYING.GPLv3')
    'FFmpeg-build-and-source.txt' = (Join-Path $repoRoot 'packaging\licenses\FFmpeg-source-build.txt')
}
foreach ($name in $ffmpegNotices.Keys) {
    $src = $ffmpegNotices[$name]
    if (-not (Test-Path -LiteralPath $src)) {
        throw "Missing repository FFmpeg notice '$src'."
    }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payloadTools $name) -Force
}

# Stage licenses into payload/licenses (Tauri/Rust installer: exclude C#-only .NET and WPF notices).
$payloadLicenses = Join-Path $srcTauri 'payload\licenses'
if (Test-Path -LiteralPath $payloadLicenses) { Remove-Item -LiteralPath $payloadLicenses -Recurse -Force }
New-Item -ItemType Directory -Force -Path $payloadLicenses | Out-Null
Copy-Item -LiteralPath (Join-Path $repoRoot 'LICENSE') -Destination (Join-Path $payloadLicenses 'LICENSE.txt') -Force
$licensesSource = Join-Path $repoRoot 'packaging\licenses'
$shippedLicenseItems = @(
    'FFmpeg-source-build.txt',
    'ffmpeg-source-build',
    'yt-dlp-LICENSE.txt',
    'yt-dlp-THIRD-PARTY.txt',
    'yt-dlp-runtime',
    'curl-8.21.0-COPYING.txt',
    'curl-zlib-1.3.1-LICENSE.txt',
    'node-LICENSE.txt',
    'WebView2-SDK-LICENSE.txt',
    'WebView2-SDK-NOTICE.txt',
    'chivo-OFL.txt',
    'zalando-sans-OFL.txt'
)
foreach ($item in $shippedLicenseItems) {
    $src = Join-Path $licensesSource $item
    if (-not (Test-Path -LiteralPath $src)) {
        throw "Missing required license item '$src'."
    }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payloadLicenses $item) -Recurse -Force
}

# Generate third-party Rust crate notices via cargo-about (offline, locked, Windows target only).
$cargoAboutExe = Join-Path $repoRoot '.tools\cargo-about\bin\cargo-about.exe'
if (-not (Test-Path -LiteralPath $cargoAboutExe)) {
    $cmd = Get-Command cargo-about -ErrorAction SilentlyContinue
    if ($cmd) { $cargoAboutExe = $cmd.Source }
}
if (-not (Test-Path -LiteralPath $cargoAboutExe)) {
    throw "cargo-about is required at '$cargoAboutExe' or on PATH to generate Rust crate notices."
}
$aboutConfig = Join-Path $repoRoot 'packaging\about.toml'
$generateNotices = Join-Path $repoRoot 'packaging\generate_rust_notices.py'
foreach ($entry in @(
    @{ manifest = 'src-tauri\Cargo.toml'; out = 'rust-src-tauri.txt' },
    @{ manifest = 'setup\Cargo.toml'; out = 'rust-setup.txt' },
    @{ manifest = 'host\Cargo.toml'; out = 'rust-host.txt' }
)) {
    $manifestPath = Join-Path $tauriRoot $entry.manifest
    $outNotice = Join-Path $payloadLicenses $entry.out
    & python $generateNotices --cargo-about $cargoAboutExe --config $aboutConfig --manifest $manifestPath --output $outNotice --repo-root $repoRoot
    if ($LASTEXITCODE -ne 0) {
        throw "Rust notice generation failed for '$manifestPath' (exit $LASTEXITCODE)."
    }
    if (-not (Test-Path -LiteralPath $outNotice) -or (Get-Item -LiteralPath $outNotice).Length -eq 0) {
        throw "Rust notice generation produced an empty or missing notice file at '$outNotice'."
    }
    $noticeText = [IO.File]::ReadAllText($outNotice)
    foreach ($placeholder in @('<year>', '<owner>', '<copyright holders>')) {
        if ($noticeText.IndexOf($placeholder, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "Rust notice file '$outNotice' still contains placeholder '$placeholder'."
        }
    }
}

# Build the Tauri desktop app and NSIS installer.
Write-Host "Building Syphon $version NSIS installer..."
Push-Location $tauriRoot
try {
    & npx tauri build --config src-tauri/nsis.conf.json -- --offline --locked
    if ($LASTEXITCODE -ne 0) { throw 'Tauri NSIS build failed.' }
} finally {
    Pop-Location
}

$nsisDir = Join-Path $TargetDir 'release\bundle\nsis'
$builtInstaller = Get-ChildItem -LiteralPath $nsisDir -Filter '*.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $builtInstaller) {
    throw "No NSIS installer executable found in '$nsisDir'."
}

$outExeName = "Syphon-Setup-$version-win-x64.exe"
$outExePath = Join-Path $OutputDirectory $outExeName
$syphonExe = Join-Path $TargetDir 'release\syphon.exe'
# Put the NSIS installer inside the setup app, with the checksums every installed file must have.
& (Join-Path $TargetDir 'release\examples\pack.exe') --files-json $InstalledFilesJson $setupExe $builtInstaller.FullName $version $outExePath `
    "tools=$payloadTools" "host=$payloadHost" "extensions=$payloadExt" "setup=$payloadSetup" "licenses=$payloadLicenses" "syphon.exe=$syphonExe"
if ($LASTEXITCODE -ne 0) { throw 'Packing the setup program failed.' }

Assert-BinaryVersionInfo -Path $syphonExe -ExpectedVersion $version
Assert-BinaryVersionInfo -Path (Join-Path $payloadHost 'syphon-host.exe') -ExpectedVersion $version
Assert-BinaryVersionInfo -Path (Join-Path $payloadSetup 'Syphon Setup.exe') -ExpectedVersion $version
Assert-BinaryVersionInfo -Path $outExePath -ExpectedVersion $version
Assert-NoDynamicVcRuntime -Path $syphonExe
Assert-NoDynamicVcRuntime -Path (Join-Path $payloadHost 'syphon-host.exe')
Assert-NoDynamicVcRuntime -Path $setupExe
$hashHex = (Get-FileHash -LiteralPath $outExePath -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $OutputDirectory 'SHA256SUMS.txt'), "$hashHex  $outExeName`r`n", [System.Text.Encoding]::ASCII)

Write-Host "Unsigned installer ready: $outExePath"
Write-Host "SHA-256: $hashHex"

if ($Sign) {
    $signedDir = Join-Path $OutputDirectory 'signed'
    $pwshCmd = Get-Command pwsh -ErrorAction SilentlyContinue
    if (-not $pwshCmd) {
        throw 'PowerShell 7 (pwsh) is required for packaging/self-sign-installer.ps1.'
    }
    & $pwshCmd.Source -File (Join-Path $PSScriptRoot 'self-sign-installer.ps1') -Installer $outExePath -OutputDirectory $signedDir
    if ($LASTEXITCODE -ne 0) { throw 'Self-signing failed.' }
}
