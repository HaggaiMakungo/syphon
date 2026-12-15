# Builds the Edge Add-ons package: Syphon-Extension-<version>-store.zip.
# The manifest is the repository's without its "key" line, so the store gives the
# extension its own ID. The zip holds the files the extension loads, found by
# following its references from the manifest, plus the licence files.
param(
    [string]$OutputDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts\extension-store')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$repoRoot = Split-Path -Parent $PSScriptRoot
$source = Join-Path $repoRoot 'extensions\syphon'

$manifestText = [IO.File]::ReadAllText((Join-Path $source 'manifest.json'))
$storeManifest = [regex]::Replace($manifestText, '(?m)^\s*"key":\s*"[^"]*",\r?\n', '')
$manifest = $storeManifest | ConvertFrom-Json
if ($manifest.PSObject.Properties.Name -contains 'key') { throw 'Could not remove the key from the manifest.' }
$version = $manifest.version

# Start from what the manifest names, then follow references inside each file.
$queue = New-Object System.Collections.Generic.Queue[string]
$found = New-Object System.Collections.Generic.SortedSet[string]
function Add-File([string]$path, [string]$from) {
    $path = ($path -split '[?#]')[0].TrimStart('/').Replace('\', '/')
    if ($path -eq '' -or $path -match '^[a-z]+:') { return }
    $full = Join-Path $source $path
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { throw "$from names $path, which is not in extensions/syphon." }
    if ($script:found.Add($path)) { $script:queue.Enqueue($path) }
}
Add-File $manifest.background.service_worker 'manifest.json'
Add-File $manifest.action.default_popup 'manifest.json'
foreach ($p in $manifest.icons.PSObject.Properties) { Add-File $p.Value 'manifest.json' }
foreach ($p in $manifest.action.default_icon.PSObject.Properties) { Add-File $p.Value 'manifest.json' }
foreach ($w in $manifest.web_accessible_resources) { foreach ($r in $w.resources) { Add-File $r 'manifest.json' } }
Get-ChildItem -LiteralPath $source -Recurse -File | Where-Object { $_.Name -match 'LICENSE|OFL' } | ForEach-Object { Add-File $_.FullName.Substring($source.Length + 1) 'licences' }

$patterns = @(
    '\bfrom\s*["'']\.?/?([^"'']+)["'']',            # import ... from "./x.js"
    '\bimport\s*\(\s*["'']\.?/?([^"'']+)["'']',     # import("./x.js")
    'getURL\(\s*["'']([^"'']+)["'']',               # chrome.runtime.getURL("x")
    '\b(?:src|href)\s*=\s*"([^"]+)"',               # HTML
    'url\(\s*["'']?([^"'')]+)["'']?\s*\)',          # CSS
    '\biconUrl\s*:\s*["'']([^"'']+)["'']',          # notifications
    '\bjs\s*:\s*\[([^\]]+)\]',                      # registered content scripts
    '\bfiles\s*:\s*\[([^\]]+)\]',                   # scripting.executeScript files
    '\["\w+",\s*"([^"]+\.(?:ttf|woff2|png))"'       # [family, "fonts/x.ttf", ...] passed to getURL
)
while ($queue.Count) {
    $path = $queue.Dequeue()
    if ($path -notmatch '\.(js|html|css)$') { continue }
    $text = [IO.File]::ReadAllText((Join-Path $source $path))
    foreach ($pattern in $patterns) {
        foreach ($m in [regex]::Matches($text, $pattern)) {
            foreach ($item in ($m.Groups[1].Value -split ',')) {
                $item = ($item.Trim().Trim('"', "'") -split '[?#]')[0]
                if ($item -match '\.(js|html|css|png|ttf|woff2|svg|json)$' -and $item -notmatch '^(https?|data|chrome|edge):') { Add-File $item $path }
            }
        }
    }
}

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$zipPath = Join-Path $OutputDirectory "Syphon-Extension-$version-store.zip"
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
$zip = [IO.Compression.ZipFile]::Open($zipPath, 'Create')
try {
    $entry = $zip.CreateEntry('manifest.json', 'Optimal')
    $writer = New-Object IO.StreamWriter($entry.Open(), (New-Object Text.UTF8Encoding($false)))
    $writer.Write($storeManifest); $writer.Dispose()
    foreach ($path in $found) {
        if ($path -eq 'manifest.json') { continue }
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, (Join-Path $source $path), $path, 'Optimal')
    }
} finally {
    $zip.Dispose()
}

# Check the result: the manifest parses without a key, and every file it names is in the zip.
$zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
try {
    $names = @($zip.Entries | ForEach-Object { $_.FullName })
    $reader = New-Object IO.StreamReader(($zip.Entries | Where-Object { $_.FullName -eq 'manifest.json' }).Open())
    $check = $reader.ReadToEnd() | ConvertFrom-Json; $reader.Dispose()
    if ($check.PSObject.Properties.Name -contains 'key') { throw 'The packaged manifest still has a key.' }
    $named = @($check.background.service_worker, $check.action.default_popup) + @($check.icons.PSObject.Properties | ForEach-Object { $_.Value }) + @($check.action.default_icon.PSObject.Properties | ForEach-Object { $_.Value }) + @($check.web_accessible_resources | ForEach-Object { $_.resources })
    $missing = @($named | Where-Object { $names -cnotcontains $_ })
    if ($missing) { throw "The zip is missing: $($missing -join ', ')" }
} finally {
    $zip.Dispose()
}

$left = @(Get-ChildItem -LiteralPath $source -Recurse -File | ForEach-Object { $_.FullName.Substring($source.Length + 1).Replace('\', '/') } | Where-Object { $names -cnotcontains $_ })
Write-Host "Wrote $zipPath ($($names.Count) files)"
if ($left) { Write-Host "Left out: $($left -join ', ')" }
Write-Host "SHA-256: $((Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant())"
