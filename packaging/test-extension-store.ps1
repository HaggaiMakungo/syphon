# Builds the Edge Add-ons package into a temporary folder and checks it.
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

$failures = 0
function Check([string]$name, [bool]$ok) {
    if ($ok) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:failures++ }
}

$out = Join-Path ([IO.Path]::GetTempPath()) ("syphon-store-" + [guid]::NewGuid().ToString('N'))
try {
    & (Join-Path $PSScriptRoot 'build-extension-store.ps1') -OutputDirectory $out | Out-Host
    $version = ([IO.File]::ReadAllText((Join-Path $repoRoot 'extensions\syphon\manifest.json')) | ConvertFrom-Json).version
    $zipPath = Join-Path $out "Syphon-Extension-$version-store.zip"
    Check "writes Syphon-Extension-$version-store.zip" (Test-Path -LiteralPath $zipPath)

    $zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        $names = @($zip.Entries | ForEach-Object { $_.FullName })
        Check 'manifest.json is at the top level' ($names -ccontains 'manifest.json')
        Check 'paths use forward slashes' (-not ($names | Where-Object { $_ -match '\\' }))
        $reader = New-Object IO.StreamReader(($zip.Entries | Where-Object { $_.FullName -eq 'manifest.json' }).Open())
        $text = $reader.ReadToEnd(); $reader.Dispose()
        $manifest = $text | ConvertFrom-Json
        Check 'the manifest has no key' (-not ($manifest.PSObject.Properties.Name -contains 'key'))
        Check 'the manifest is otherwise the repository one' ($text -ceq ([regex]::Replace([IO.File]::ReadAllText((Join-Path $repoRoot 'extensions\syphon\manifest.json')), '(?m)^\s*"key":\s*"[^"]*",\r?\n', '')))
        $named = @($manifest.background.service_worker, $manifest.action.default_popup) + @($manifest.icons.PSObject.Properties | ForEach-Object { $_.Value }) + @($manifest.action.default_icon.PSObject.Properties | ForEach-Object { $_.Value }) + @($manifest.web_accessible_resources | ForEach-Object { $_.resources })
        foreach ($file in $named) { Check "has $file" ($names -ccontains $file) }
        foreach ($file in @('popup.js', 'page-links.html', 'page-links.js', 'media-model.js', 'video-button.js', 'handoff.js', 'icon.png', 'arachne-popup.css', 'page-links.css', 'Phosphor-Icons-LICENSE.txt', 'fonts/chivo-OFL.txt')) { Check "has $file" ($names -ccontains $file) }
        foreach ($file in @('package.json')) { Check "leaves out $file" (-not ($names -ccontains $file)) }
    } finally {
        $zip.Dispose()
    }
} finally {
    if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
}

if ($failures) { Write-Host "$failures failed"; exit 1 }
Write-Host 'all passed'
