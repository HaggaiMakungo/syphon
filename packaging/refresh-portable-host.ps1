param([Parameter(Mandatory)][string]$PortableRoot)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $PortableRoot).Path
$hostFolder = Join-Path $root 'host'
$settingsPath = Join-Path $hostFolder 'host-settings.json'
$manifestPath = Join-Path $hostFolder 'com.syphon.downloads.json'
$settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$settings.desktopPath = Join-Path $root 'app/Syphon.exe'
$settings.desktopArguments = @('--background', '--data', (Join-Path $root 'test-data'))
$settings.dotnetRoot = Join-Path $root 'app/dotnet'
$settings.pipeServerPath = Join-Path $root 'app/Bridge.exe'
$hash = [Security.Cryptography.SHA256]::Create()
try {
    $bytes = $hash.ComputeHash([Text.Encoding]::UTF8.GetBytes($root.ToUpperInvariant()))
    $settings.pipeName = 'Syphon.Qt.' + ([BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant().Substring(0, 24))
} finally {
    $hash.Dispose()
}
$manifest.path = Join-Path $hostFolder 'Syphon.NativeHost.exe'
foreach ($entry in @(@{ Path = $settingsPath; Value = $settings }, @{ Path = $manifestPath; Value = $manifest })) {
    $json = $entry.Value | ConvertTo-Json -Depth 8
    if ($json -ne (Get-Content -LiteralPath $entry.Path -Raw).Trim()) {
        [IO.File]::WriteAllText($entry.Path, $json)
    }
}
