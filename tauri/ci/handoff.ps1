# Proves both native hosts (C# and Rust) can hand downloads to the Rust app's pipe server.
# Everything happens in a temporary folder on a random pipe; the browser, the registry and the
# installed app are never touched.
#   powershell -File tauri/ci/handoff.ps1
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$work = Join-Path $env:TEMP ('syphon-handoff-' + [Guid]::NewGuid().ToString('N'))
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
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\engine\Cargo.toml'), '--bin', 'testserver')
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\core\Cargo.toml'), '--example', 'interop')
Invoke-Build @('build', '--manifest-path', (Join-Path $repo 'tauri\host\Cargo.toml'))
$testserver = Join-Path $repo 'tauri\engine\target\debug\testserver.exe'
$receiver = Join-Path $repo 'tauri\core\target\debug\examples\interop.exe'
$rustHost = Join-Path $repo 'tauri\host\target\debug\syphon-host.exe'

$dotnetRoot = Join-Path $repo '.tools\dotnet'
$dotnet = Join-Path $dotnetRoot 'dotnet.exe'
if (-not (Test-Path $dotnet)) { $dotnet = 'dotnet'; $dotnetRoot = $null }
& $dotnet build (Join-Path $repo 'src\Syphon.NativeHost') -c Release --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw 'The C# native host did not build.' }
$csharpBuild = Join-Path $repo 'src\Syphon.NativeHost\bin\Release\net10.0-windows'

$script:started = @()
function Start-Piped([string]$file, [string]$arguments) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $file
    $info.Arguments = $arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    if ($dotnetRoot) { $info.EnvironmentVariables['DOTNET_ROOT'] = $dotnetRoot; $info.EnvironmentVariables['DOTNET_ROOT_X64'] = $dotnetRoot }
    $process = [System.Diagnostics.Process]::Start($info)
    $script:started += $process
    # Drain stderr so a chatty failure cannot block the process.
    return @{ Process = $process; Errors = $process.StandardError.ReadToEndAsync() }
}

function Read-Line($channel) {
    $pending = $channel.Process.StandardOutput.ReadLineAsync()
    if (-not $pending.Wait(60000)) { return $null }
    return $pending.Result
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
    if (-not $channel.Process.WaitForExit(45000)) { $channel.Process.Kill(); throw 'The host did not finish.' }
    if (-not $copy.Wait(5000)) { throw 'The host output did not end.' }
    $bytes = $output.ToArray()
    if ($bytes.Length -lt 4 -or [BitConverter]::ToUInt32($bytes, 0) -ne $bytes.Length - 4) { throw "The host wrote no single frame: $($channel.Errors.Result)" }
    return $utf8.GetString($bytes, 4, $bytes.Length - 4) | ConvertFrom-Json
}

function Assert([bool]$condition, [string]$otherwise) {
    if (-not $condition) { throw $otherwise }
}

$passed = 0
try {
    # 20 MiB, enough to be split across connections.
    $listener = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Loopback), 0
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    $server = Start-Piped $testserver "20 $port ranges"
    $line = Read-Line $server
    if ($line -notmatch 'at (\S+) sha256=([0-9a-f]{64})') { throw "The test server did not start: $line" }
    $url = $Matches[1]
    $sha256 = $Matches[2]

    foreach ($kind in 'csharp', 'rust') {
        $pipe = 'Syphon.Test.' + [Guid]::NewGuid().ToString('N')
        $data = Join-Path $work "$kind-app"
        $app = Start-Piped $receiver "serve `"$data\store`" $pipe `"$data\downloads`""
        $line = Read-Line $app
        if ($line -ne 'serving') { throw "The receiver did not start: $line $($app.Errors.Result)" }

        if ($kind -eq 'csharp') { $files = @(Get-ChildItem -File -LiteralPath $csharpBuild | ForEach-Object FullName); $name = 'Syphon.NativeHost.exe' }
        else { $files = @($rustHost); $name = 'syphon-host.exe' }
        $good = Join-Path (New-HostFolder "$kind-host" $files $receiver $pipe) $name
        # An existing file that is not the program serving the pipe, and cannot be started.
        $other = Join-Path $work "$kind-other.txt"
        [IO.File]::WriteAllText($other, 'not the app', $utf8)
        $stranger = Join-Path (New-HostFolder "$kind-stranger" $files $other $pipe) $name

        $id = [Guid]::NewGuid().ToString()
        $script:taskId = $null
        $checks = [ordered]@{
            'ping is ready' = {
                $reply = Send-Native $good @{ action = 'ping'; requestId = [Guid]::NewGuid().ToString() }
                Assert ($reply.status -eq 'ready') "$($reply.status): $($reply.message) $($reply.errorCode)"
            }
            'a download arrives intact' = {
                $reply = Send-Native $good @{ action = 'download'; requestId = $id; url = $url }
                Assert ($reply.status -eq 'accepted') "$($reply.status): $($reply.message) $($reply.errorCode)"
                $script:taskId = $reply.taskId
                $deadline = (Get-Date).AddSeconds(60)
                while ($reply.taskState -ne 'Completed' -and (Get-Date) -lt $deadline) {
                    Start-Sleep -Milliseconds 200
                    $reply = Send-Native $good @{ action = 'status'; requestId = $id }
                }
                Assert ($reply.taskState -eq 'Completed') "still $($reply.taskState)"
                $actual = (Get-FileHash -LiteralPath (Join-Path $data 'downloads\Misc\file.bin') -Algorithm SHA256).Hash.ToLowerInvariant()
                Assert ($actual -eq $sha256) "hash $actual, expected $sha256"
            }
            'a repeat is the same task' = {
                $reply = Send-Native $good @{ action = 'download'; requestId = $id; url = $url }
                Assert ($reply.status -eq 'accepted' -and $reply.taskId -eq $script:taskId) "$($reply.status) $($reply.taskId)"
                $count = @(Get-ChildItem -Recurse -File -LiteralPath (Join-Path $data 'downloads')).Count
                Assert ($count -eq 1) "$count files"
            }
            'another program gets nothing' = {
                $unsent = [Guid]::NewGuid().ToString()
                $reply = Send-Native $stranger @{ action = 'download'; requestId = $unsent; url = $url }
                Assert ($reply.status -eq 'unavailable') "$($reply.status): $($reply.message)"
                $reply = Send-Native $good @{ action = 'status'; requestId = $unsent }
                Assert ($reply.status -eq 'not_found') "the receiver saw the request: $($reply.status)"
            }
        }
        foreach ($check in $checks.Keys) {
            try { & $checks[$check]; $passed++; Write-Output "ok   $kind host: $check" }
            catch { Write-Output "FAIL $kind host: $check : $_" }
        }
        $app.Process.Kill()
        [void]$app.Process.WaitForExit(10000)
    }
}
finally {
    foreach ($process in $script:started) { if (-not $process.HasExited) { $process.Kill(); [void]$process.WaitForExit(10000) } }
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}
Write-Output "$passed/8 handoff checks passed"
if ($passed -ne 8) { exit 1 }
