<#
.SYNOPSIS
Signs a finished installer with the update key and writes the latest.json that Syphon checks.

.DESCRIPTION
Run it on the installer exactly as it will be published: after any Windows code signing, because that
changes the file. It writes <installer>.sig and latest.json next to the installer. latest.json goes to
updates/latest.json on the gh-pages branch, and only once the release and its installer are public.

The private key stays with the maintainer. Pass its path, or set TAURI_SIGNING_PRIVATE_KEY_PATH. The
script asks for the key's password without showing it, unless TAURI_SIGNING_PRIVATE_KEY_PASSWORD is set.
Its public half is tauri/src-tauri/updater.pub.
#>
param(
    [Parameter(Mandatory = $true)][string]$Installer,
    [string]$KeyPath = $env:TAURI_SIGNING_PRIVATE_KEY_PATH,
    [string]$Notes = ''
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot

$file = Get-Item -LiteralPath $Installer
if ($file.Name -notmatch '^Syphon-Setup-(?<version>\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)-win-x64\.exe$') {
    throw "Expected an installer named Syphon-Setup-<version>-win-x64.exe, not '$($file.Name)'."
}
$version = $Matches.version
$appVersion = (Get-Content -LiteralPath (Join-Path $repoRoot 'tauri\src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
if ($version -ne $appVersion) { throw "The installer is $version but the app in this checkout is $appVersion." }
if (-not $KeyPath -or -not (Test-Path -LiteralPath $KeyPath)) { throw 'Give -KeyPath or set TAURI_SIGNING_PRIVATE_KEY_PATH to the update key.' }
$publicKey = (Get-Content -LiteralPath (Join-Path $repoRoot 'tauri\src-tauri\updater.pub') -Raw).Trim()
if (-not $publicKey) { throw 'tauri/src-tauri/updater.pub is empty, so no copy of Syphon could check this signature.' }

$password = if ($env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
} else {
    # Asked for here, without echo, so it never sits in the console history. Press Enter for a key with no password.
    $secure = Read-Host 'Update key password' -AsSecureString
    $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr) }
}
Push-Location (Join-Path $repoRoot 'tauri')
try {
    # One argument, so an empty password survives Windows PowerShell 5.1, which drops empty arguments.
    & npx tauri signer sign -f $KeyPath "--password=$password" --app-version $version $file.FullName | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Signing the installer failed.' }
} finally {
    $password = $null
    Pop-Location
}
$signature = (Get-Content -LiteralPath "$($file.FullName).sig" -Raw).Trim()

# The key that signed must be the one the app trusts: both name the same key ID.
$keyId = {
    param($b64)
    $line = ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($b64)) -split "`n")[1].Trim()
    [BitConverter]::ToString([Convert]::FromBase64String($line), 2, 8)
}
if ((& $keyId $signature) -ne (& $keyId $publicKey)) { Remove-Item -LiteralPath "$($file.FullName).sig"; throw 'This key is not the one in updater.pub. Installed copies would refuse the update.' }

$feed = [ordered]@{
    version   = $version
    url       = "https://github.com/HaggaiMakungo/syphon/releases/download/v$version/$($file.Name)"
    size      = $file.Length
    sha256    = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    signature = $signature
    notes     = $Notes
    pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
}
$out = Join-Path $file.DirectoryName 'latest.json'
[IO.File]::WriteAllText($out, ($feed | ConvertTo-Json), (New-Object Text.UTF8Encoding $false))
Write-Host "Wrote $out and $($file.Name).sig"
Write-Host 'Publish latest.json as updates/latest.json on gh-pages after the release and its installer are public.'
