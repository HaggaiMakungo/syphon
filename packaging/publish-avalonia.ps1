$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$dotnet = Join-Path $root '.tools\dotnet\dotnet.exe'
if (-not (Test-Path -LiteralPath $dotnet)) {
    $dotnet = (Get-Command dotnet -ErrorAction Stop).Source
}

$outputRoot = Join-Path $root 'artifacts\release-avalonia'
$appOut = Join-Path $outputRoot 'app'
$hostOut = Join-Path $outputRoot 'host'
$extOut = Join-Path $outputRoot 'extensions'

if (Test-Path -LiteralPath $outputRoot) {
    Remove-Item -LiteralPath $outputRoot -Recurse -Force
}

New-Item -ItemType Directory -Path $appOut, $hostOut, $extOut -Force | Out-Null

Push-Location $root
try {
    & $dotnet publish 'src\Syphon.App\Syphon.App.csproj' -c Release -o $appOut -tl:off
    if ($LASTEXITCODE -ne 0) { throw 'Syphon.App publish failed.' }

    & $dotnet publish 'src\Syphon.NativeHost\Syphon.NativeHost.csproj' -c Release -o $hostOut -tl:off
    if ($LASTEXITCODE -ne 0) { throw 'Syphon.NativeHost publish failed.' }

    Copy-Item -Path 'extensions\syphon\*' -Destination $extOut -Recurse -Force

    foreach ($required in @(
        (Join-Path $appOut 'Syphon.exe'),
        (Join-Path $hostOut 'Syphon.NativeHost.exe'),
        (Join-Path $extOut 'manifest.json')
    )) {
        if (-not (Test-Path -LiteralPath $required)) {
            throw "Expected release artifact missing: $required"
        }
    }

    Write-Output "Published Avalonia release package to $outputRoot"
}
finally {
    Pop-Location
}
