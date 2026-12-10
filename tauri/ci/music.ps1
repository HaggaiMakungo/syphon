# Proves a playlist and a Spotify album download to the end in the Rust app, and that the C# engine
# reads their records and leaves their groups as they were. Everything is served from this machine,
# in a temporary folder; yt-dlp and Node.js are stand-ins, FFmpeg and FFprobe are real.
#   powershell -File tauri/ci/music.ps1
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$work = Join-Path $env:TEMP ('syphon-music-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
$utf8 = New-Object System.Text.UTF8Encoding $false
[Console]::InputEncoding = $utf8

$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) { $cargo = 'cargo' }
function Invoke-Build([string[]]$arguments) {
    # cargo writes progress to stderr, which Windows PowerShell would otherwise treat as an error.
    $ErrorActionPreference = 'Continue'
    & $cargo @arguments --quiet
    if ($LASTEXITCODE -ne 0) { throw "cargo $arguments failed" }
}
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\core\Cargo.toml'), '--example', 'interop', '--bin', 'fake-media-tool')
$coreTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'tauri\core\target' }
$receiver = Join-Path $coreTarget 'debug\examples\interop.exe'
$fake = Join-Path $coreTarget 'debug\fake-media-tool.exe'

$dotnetRoot = Join-Path $repo '.tools\dotnet'
$dotnet = Join-Path $dotnetRoot 'dotnet.exe'
if (-not (Test-Path $dotnet)) { $dotnet = 'dotnet'; $dotnetRoot = $null }
& $dotnet build (Join-Path $repo 'src\Syphon.Sidecar') -c Release -r win-x64 --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw 'The C# sidecar did not build.' }
$sidecar = Join-Path $repo 'src\Syphon.Sidecar\bin\Release\net10.0\win-x64\Syphon.Sidecar.exe'

function Find-Tool([string]$name) {
    $folders = @($env:SYPHON_MEDIA_DIRECTORY, 'C:\ffmpeg\bin', (Join-Path $repo '.tools\media')) | Where-Object { $_ }
    foreach ($folder in $folders) {
        $file = Join-Path $folder "$name.exe"
        if (Test-Path $file) { return $file }
    }
    return (Get-Command "$name.exe").Source
}
$ffmpeg = Find-Tool 'ffmpeg'
$ffprobe = Find-Tool 'ffprobe'

# Stand-ins for yt-dlp and Node.js, so nothing here can reach the internet.
$tools = Join-Path $work 'tools'
New-Item -ItemType Directory -Force -Path $tools | Out-Null
Copy-Item -LiteralPath $fake -Destination (Join-Path $tools 'yt-dlp.exe')
Copy-Item -LiteralPath $fake -Destination (Join-Path $tools 'node.exe')

$script:started = @()
function Start-Piped([string]$file, [string]$arguments, [hashtable]$environment = @{}) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $file
    $info.Arguments = $arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    if ($dotnetRoot) { $info.EnvironmentVariables['DOTNET_ROOT'] = $dotnetRoot; $info.EnvironmentVariables['DOTNET_ROOT_X64'] = $dotnetRoot }
    foreach ($key in $environment.Keys) { $info.EnvironmentVariables[$key] = $environment[$key] }
    $process = [System.Diagnostics.Process]::Start($info)
    $script:started += $process
    # Drain stderr so a chatty failure cannot block the process.
    return @{ Process = $process; Pending = $null; Errors = $process.StandardError.ReadToEndAsync() }
}

function Read-Line($channel) {
    if ($null -eq $channel.Pending) { $channel.Pending = $channel.Process.StandardOutput.ReadLineAsync() }
    if (-not $channel.Pending.Wait(60000)) { return $null }
    $line = $channel.Pending.Result
    $channel.Pending = $null
    return $line
}

function Stop-Channel($channel) {
    if (-not $channel.Process.HasExited) { $channel.Process.Kill() }
    [void]$channel.Process.WaitForExit(10000)
}

function Assert([bool]$condition, [string]$otherwise) {
    if (-not $condition) { throw $otherwise }
}

# A one-second tone for yt-dlp to "download", the album page and its cover.
$tone = Join-Path $work 'tone.mp3'
& $ffmpeg -v error -y -f lavfi -i 'sine=frequency=440' -t 1 $tone
if ($LASTEXITCODE -ne 0) { throw 'The test tone could not be made.' }
$site = Join-Path $work 'site'
New-Item -ItemType Directory -Force -Path (Join-Path $site 'image'), (Join-Path $site 'embed\album') | Out-Null
& $ffmpeg -v error -y -f lavfi -i 'color=red:s=64x64' -frames:v 1 -f image2 (Join-Path $site 'image\abcdef0123456789abcdef01')
if ($LASTEXITCODE -ne 0) { throw 'The test cover could not be made.' }
Copy-Item -LiteralPath (Join-Path $repo 'tauri\core\tests\fixtures\spotify\album.html') -Destination (Join-Path $site 'embed\album\2222222222222222222222')

$video = @{ title = 'Upload'; duration = 201; formats = @(@{ format_id = '137'; vcodec = 'avc1'; acodec = 'aac'; ext = 'mp4'; height = 1080; width = 1920 }) }
$playlist = @{ title = 'Road trip'; entries = @(@{ id = 'aaaaaaaaaaa'; title = 'First'; duration = 201 }, @{ id = 'bbbbbbbbbbb'; title = 'Second'; duration = 201 }) }
$fakeScript = @{
    stdout = ($video | ConvertTo-Json -Depth 6 -Compress)
    download = @{ write = @{ ext = 'mp3'; from = $tone } }
    responses = @(@{ when = 'playlist?list='; stdout = ($playlist | ConvertTo-Json -Depth 6 -Compress) })
}
[IO.File]::WriteAllText((Join-Path $tools 'fake.json'), ($fakeScript | ConvertTo-Json -Depth 8), $utf8)

$data = Join-Path $work 'rust-app'

# What the store holds about each task's playlist or album.
function Get-Groups {
    $reader = Start-Piped $receiver "groups `"$data\store`""
    $lines = @()
    while (($line = Read-Line $reader) -ne 'open') {
        if ($null -eq $line) { throw "The store did not open: $($reader.Errors.Result)" }
        $lines += $line
    }
    [void]$reader.Process.WaitForExit(10000)
    return ($lines | Sort-Object) -join "`n"
}

function Test-Collections {
    $run = Start-Piped $receiver "collection `"$data`" $port" @{ SYPHON_MEDIA_DIRECTORY = $tools }
    $finished = @()
    while (($line = Read-Line $run) -ne 'done') {
        if ($null -eq $line) { throw "The run stopped: $($finished -join '; ') $($run.Errors.Result)" }
        $finished += $line
    }
    Assert ($finished.Count -eq 3 -and @($finished -like 'finished Completed *').Count -eq 3) ($finished -join '; ')
    $track = Get-ChildItem -Recurse -File -LiteralPath (Join-Path $data 'downloads\The Record')
    $streams = & $ffprobe -v error -show_entries stream=codec_type -of csv=p=0 $track.FullName
    Assert (@($streams) -contains 'video') "no cover: $streams"
}

function Test-CSharpReads {
    $before = Get-Groups
    Assert ($before -match 'Road trip' -and $before -match 'The Record') "no groups: $before"
    $csharp = Start-Piped $sidecar '' @{ SYPHON_SPIKE_DATA = $data; SYPHON_SPIKE_DOWNLOADS = (Join-Path $data 'downloads') }
    $line = Read-Line $csharp
    if ($line -notmatch '"event":"ready"') { throw "The C# engine did not open: $line $($csharp.Errors.Result)" }
    $csharp.Process.StandardInput.WriteLine('{"id":1,"cmd":"list"}')
    do {
        $line = Read-Line $csharp
        Assert ($null -ne $line) 'The C# engine did not answer.'
        $message = $line | ConvertFrom-Json
    } while ($message.id -ne 1)
    $tasks = @($message.result | ForEach-Object { $_ })
    Assert ($tasks.Count -eq 3 -and @($tasks | Where-Object { $_.state -eq 'Completed' }).Count -eq 3) "C# sees: $line"
    # Closed properly, so whatever it saves is saved before the store is read again.
    $csharp.Process.StandardInput.Close()
    Assert ($csharp.Process.WaitForExit(20000)) 'The C# engine did not close.'
    $after = Get-Groups
    Assert ($after -ceq $before) "the groups changed:`n$before`n$after"
}

$passed = 0
try {
    $listener = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Loopback), 0
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    $server = Start-Piped $receiver "site `"$site`" $port"
    $line = Read-Line $server
    if ($line -ne 'serving') { throw "The site did not start: $line $($server.Errors.Result)" }

    $checks = [ordered]@{
        'a playlist and a Spotify album download to the end' = { Test-Collections }
        'the C# engine lists them and keeps their groups' = { Test-CSharpReads }
    }
    foreach ($check in $checks.Keys) {
        try { & $checks[$check]; $passed++; Write-Output "ok   $check" }
        catch { Write-Output "FAIL $check : $_" }
    }
}
finally {
    foreach ($process in $script:started) { if (-not $process.HasExited) { $process.Kill(); [void]$process.WaitForExit(10000) } }
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}
Write-Output "$passed/2 music checks passed"
if ($passed -ne 2) { exit 1 }
