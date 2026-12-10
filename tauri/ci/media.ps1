# Proves both native hosts can look up and download media through the Rust app's pipe, and that the
# C# engine can read the record afterwards. Everything is served from this machine, in a temporary
# folder on a random pipe; yt-dlp and Node.js are stand-ins, FFmpeg and FFprobe are real.
#   powershell -File tauri/ci/media.ps1
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$work = Join-Path $env:TEMP ('syphon-media-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
$utf8 = New-Object System.Text.UTF8Encoding $false
[Console]::InputEncoding = $utf8
$origin = 'chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/'

$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) { $cargo = 'cargo' }
function Invoke-Build([string[]]$arguments) {
    # cargo writes progress to stderr, which Windows PowerShell would otherwise treat as an error.
    $ErrorActionPreference = 'Continue'
    & $cargo @arguments --quiet
    if ($LASTEXITCODE -ne 0) { throw "cargo $arguments failed" }
}
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\core\Cargo.toml'), '--example', 'interop', '--bin', 'fake-media-tool')
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\host\Cargo.toml'))
$coreTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'tauri\core\target' }
$hostTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'tauri\host\target' }
$receiver = Join-Path $coreTarget 'debug\examples\interop.exe'
$fake = Join-Path $coreTarget 'debug\fake-media-tool.exe'
$rustHost = Join-Path $hostTarget 'debug\syphon-host.exe'

$dotnetRoot = Join-Path $repo '.tools\dotnet'
$dotnet = Join-Path $dotnetRoot 'dotnet.exe'
if (-not (Test-Path $dotnet)) { $dotnet = 'dotnet'; $dotnetRoot = $null }
foreach ($project in 'src\Syphon.NativeHost', 'src\Syphon.Sidecar') {
    # The sidecar's path below is the win-x64 one, which a plain build does not make.
    $target = if ($project -like '*Sidecar') { @('-r', 'win-x64') } else { @() }
    & $dotnet build (Join-Path $repo $project) -c Release @target --nologo -v quiet
    if ($LASTEXITCODE -ne 0) { throw "$project did not build." }
}
$csharpBuild = Join-Path $repo 'src\Syphon.NativeHost\bin\Release\net10.0-windows'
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

# A four-second test picture and tone, as an HLS stream.
$site = Join-Path $work 'site'
New-Item -ItemType Directory -Force -Path $site | Out-Null
& $ffmpeg -v error -y -f lavfi -i 'testsrc=size=320x240:rate=25' -f lavfi -i 'sine=frequency=440' -t 4 -c:v mpeg4 -c:a aac -bsf:v dump_extra -f hls -hls_time 1 -hls_playlist_type vod (Join-Path $site 'talk.m3u8')
if ($LASTEXITCODE -ne 0) { throw 'The test clip could not be made.' }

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

# A copy of a host with settings of its own, as the connection script installs it.
function New-HostFolder([string]$name, [string[]]$files, [string]$desktop, [string]$pipe) {
    $folder = Join-Path $work $name
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    foreach ($file in $files) { Copy-Item -LiteralPath $file -Destination $folder }
    $settings = @{ desktopPath = $desktop; allowedOrigins = @($origin); pipeName = $pipe } | ConvertTo-Json
    [IO.File]::WriteAllText((Join-Path $folder 'host-settings.json'), $settings, $utf8)
    return $folder
}

# One browser message in, one reply out, as Chrome does it.
function Send-Native([string]$executable, [hashtable]$message) {
    $message.version = 1
    $body = $utf8.GetBytes(($message | ConvertTo-Json -Compress))
    $channel = Start-Piped $executable $origin
    $stdin = $channel.Process.StandardInput.BaseStream
    $stdin.Write([BitConverter]::GetBytes([uint32]$body.Length), 0, 4)
    $stdin.Write($body, 0, $body.Length)
    $stdin.Flush()
    $channel.Process.StandardInput.Close()
    $output = New-Object IO.MemoryStream
    $copy = $channel.Process.StandardOutput.BaseStream.CopyToAsync($output)
    if (-not $channel.Process.WaitForExit(60000)) { $channel.Process.Kill(); throw 'The host did not finish.' }
    if (-not $copy.Wait(5000)) { throw 'The host output did not end.' }
    $bytes = $output.ToArray()
    if ($bytes.Length -lt 4 -or [BitConverter]::ToUInt32($bytes, 0) -ne $bytes.Length - 4) { throw "The host wrote no single frame: $($channel.Errors.Result)" }
    return $utf8.GetString($bytes, 4, $bytes.Length - 4) | ConvertFrom-Json
}

function Assert([bool]$condition, [string]$otherwise) {
    if (-not $condition) { throw $otherwise }
}

# Looks the stream up and saves it as MP3, as the extension's media menu does.
function Test-Host([string]$kind) {
    $pipe = 'Syphon.Test.' + [Guid]::NewGuid().ToString('N')
    $data = Join-Path $work "$kind-app"
    $app = Start-Piped $receiver "serve `"$data\store`" $pipe `"$data\downloads`"" @{ SYPHON_MEDIA_DIRECTORY = $tools }
    $line = Read-Line $app
    if ($line -ne 'serving') { throw "The receiver did not start: $line $($app.Errors.Result)" }

    if ($kind -eq 'csharp') { $files = @(Get-ChildItem -File -LiteralPath $csharpBuild | ForEach-Object FullName); $name = 'Syphon.NativeHost.exe' }
    else { $files = @($rustHost); $name = 'syphon-host.exe' }
    $native = Join-Path (New-HostFolder "$kind-host" $files $receiver $pipe) $name

    $look = [Guid]::NewGuid().ToString()
    $reply = Send-Native $native @{ action = 'media-inspect'; requestId = $look; url = $url }
    Assert ($reply.status -eq 'ready') "$($reply.status): $($reply.message) $($reply.errorCode)"
    Assert ($reply.media.hasAudio -and @($reply.media.qualities).Count -eq 1) "media: $($reply.media | ConvertTo-Json -Compress)"

    $id = [Guid]::NewGuid().ToString()
    $reply = Send-Native $native @{ action = 'download'; requestId = $id; url = $url; format = 'mp3'; audioStream = @($reply.media.qualities)[0].audioStream; inspectionId = $look; title = 'A talk' }
    Assert ($reply.status -eq 'accepted') "$($reply.status): $($reply.message) $($reply.errorCode)"
    $deadline = (Get-Date).AddSeconds(60)
    while ($reply.taskState -notin 'Completed', 'Failed' -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 200
        $reply = Send-Native $native @{ action = 'status'; requestId = $id }
    }
    Assert ($reply.taskState -eq 'Completed') "still $($reply.taskState)"
    $codec = & $ffprobe -v error -show_entries stream=codec_name -of csv=p=0 (Join-Path $data 'downloads\A talk.mp3')
    Assert ("$codec".Trim() -eq 'mp3') "not a playable MP3: $codec"
    Stop-Channel $app
}

# The C# engine opens the store the Rust app wrote.
function Test-CSharpReads {
    $data = Join-Path $work 'rust-app'
    $csharp = Start-Piped $sidecar '' @{ SYPHON_SPIKE_DATA = $data; SYPHON_SPIKE_DOWNLOADS = (Join-Path $data 'downloads') }
    $line = Read-Line $csharp
    if ($line -notmatch '"event":"ready"') { throw "The C# engine did not open: $line $($csharp.Errors.Result)" }
    $csharp.Process.StandardInput.WriteLine('{"id":1,"cmd":"list"}')
    do {
        $line = Read-Line $csharp
        if ($null -eq $line) { throw 'The C# engine did not answer.' }
        $message = $line | ConvertFrom-Json
    } while ($message.id -ne 1)
    $tasks = @($message.result | ForEach-Object { $_ })
    Assert ($tasks.Count -eq 1 -and $tasks[0].name -eq 'A talk.mp3' -and $tasks[0].state -eq 'Completed') "C# sees: $line"
    Stop-Channel $csharp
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
    $url = "http://127.0.0.1:$port/talk.m3u8"

    $checks = [ordered]@{
        'csharp host: a stream is saved as MP3' = { Test-Host 'csharp' }
        'rust host: a stream is saved as MP3' = { Test-Host 'rust' }
        'the C# engine lists the media download as completed' = { Test-CSharpReads }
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
Write-Output "$passed/3 media checks passed"
if ($passed -ne 3) { exit 1 }
