# Proves the C# engine and the Rust coordinator can take over each other's download history.
# Everything happens in a temporary folder; the installed app and its data are never opened.
#   powershell -File tauri/ci/interop.ps1
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$work = Join-Path $env:TEMP ('syphon-interop-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
[Console]::InputEncoding = New-Object System.Text.UTF8Encoding $false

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
$testserver = Join-Path $repo 'tauri\engine\target\debug\testserver.exe'
$rust = Join-Path $repo 'tauri\core\target\debug\examples\interop.exe'

$sidecar = Join-Path $repo 'src\Syphon.Sidecar\bin\Release\net10.0\win-x64\Syphon.Sidecar.exe'
if (-not (Test-Path $sidecar)) {
    $dotnet = Join-Path $repo '.tools\dotnet\dotnet.exe'
    if (-not (Test-Path $dotnet)) { $dotnet = 'dotnet' }
    & $dotnet build (Join-Path $repo 'src\Syphon.Sidecar') -c Release -r win-x64 --nologo -v quiet
    if ($LASTEXITCODE -ne 0) { throw 'The C# sidecar did not build.' }
}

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
    foreach ($key in $environment.Keys) { $info.EnvironmentVariables[$key] = $environment[$key] }
    $process = [System.Diagnostics.Process]::Start($info)
    $script:started += $process
    # Drain stderr so a chatty failure cannot block the process.
    $channel = @{ Process = $process; Pending = $null; Errors = $process.StandardError.ReadToEndAsync() }
    return $channel
}

function Read-Line($channel, [int]$milliseconds = 60000) {
    if ($null -eq $channel.Pending) { $channel.Pending = $channel.Process.StandardOutput.ReadLineAsync() }
    if (-not $channel.Pending.Wait($milliseconds)) { return $null }
    $line = $channel.Pending.Result
    $channel.Pending = $null
    return $line
}

function Stop-Channel($channel) {
    if (-not $channel.Process.HasExited) { $channel.Process.Kill() }
    [void]$channel.Process.WaitForExit(10000)
}

function Start-Server([int]$delayMilliseconds) {
    $listener = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Loopback), 0
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    $server = Start-Piped $testserver "64 $port ranges $delayMilliseconds"
    $line = Read-Line $server
    if ($line -notmatch 'at (\S+) sha256=([0-9a-f]{64})') { throw "The test server did not start: $line" }
    return @{ Channel = $server; Url = $Matches[1]; Sha256 = $Matches[2] }
}

function Start-CSharp([string]$data) {
    $channel = Start-Piped $sidecar '' @{ SYPHON_SPIKE_DATA = $data; SYPHON_SPIKE_DOWNLOADS = (Join-Path $data 'downloads') }
    $line = Read-Line $channel
    if ($line -notmatch '"event":"ready"') { throw "The C# engine did not open: $line $($channel.Errors.Result)" }
    $channel.Id = 0
    return $channel
}

function Send-CSharp($channel, [hashtable]$command) {
    $channel.Id++
    $command.id = $channel.Id
    $channel.Process.StandardInput.WriteLine(($command | ConvertTo-Json -Compress))
    while ($true) {
        $line = Read-Line $channel
        if ($null -eq $line) { throw "The C# engine did not answer $($command.cmd)." }
        $message = $line | ConvertFrom-Json
        if ($message.id -eq $channel.Id) {
            if (-not $message.ok) { throw "The C# engine refused $($command.cmd): $($message.error)" }
            return $message.result
        }
    }
}

# The C# engine's tasks, once one of them satisfies $until.
function Wait-CSharp($channel, [scriptblock]$until, [string]$what) {
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Date) -lt $deadline) {
        $tasks = @(Send-CSharp $channel @{ cmd = 'list' } | ForEach-Object { $_ })
        if (@($tasks | Where-Object $until).Count -gt 0) { return $tasks }
        Start-Sleep -Milliseconds 200
    }
    throw "Timed out waiting for the C# engine: $what. Last: $($tasks | ConvertTo-Json -Compress)"
}

# Runs the Rust driver until a line matches, and returns that line.
function Wait-Rust($channel, [string]$pattern) {
    while ($true) {
        $line = Read-Line $channel
        if ($null -eq $line) { throw "The Rust driver stopped before '$pattern': $($channel.Errors.Result)" }
        if ($line -match $pattern) { return $line }
    }
}

function Assert-Hash([string]$file, [string]$expected) {
    $actual = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { throw "$file has hash $actual, expected $expected" }
}

# Lets the Rust driver download until a quarter is committed, then kills it.
function Stop-RustMidway([string]$data, [string]$url, [string]$file, [int]$connections) {
    $driver = Start-Piped $rust "download `"$data\store`" $url `"$file`" $connections"
    while ($true) {
        $line = Wait-Rust $driver '^committed '
        if ([long]($line -split ' ')[1] -ge 16MB) { break }
    }
    Stop-Channel $driver
}

function Test-CSharpToRust {
    $server = Start-Server 30
    $data = Join-Path $work 'csharp-first'
    $csharp = Start-CSharp $data
    $added = Send-CSharp $csharp @{ cmd = 'add'; url = $server.Url; name = 'a.bin' }
    $tasks = Wait-CSharp $csharp { $_.received -ge 16MB } 'a quarter of the file'
    if (@($tasks)[0].state -eq 'Completed') { throw 'The download finished before it could be interrupted.' }
    Stop-Channel $csharp
    $driver = Start-Piped $rust "resume `"$data\store`""
    $result = Wait-Rust $driver '^finished '
    if ($result -notmatch '^finished Completed ') { throw "Rust could not finish the C# download: $result" }
    Assert-Hash (Join-Path $data 'downloads\a.bin') $server.Sha256
    Stop-Channel $server.Channel
}

function Test-RustToCSharp {
    $server = Start-Server 15
    $data = Join-Path $work 'rust-first'
    $downloads = Join-Path $data 'downloads'
    New-Item -ItemType Directory -Force -Path $downloads | Out-Null
    # One finished download, one interrupted on a single connection, one interrupted while split.
    $finished = Start-Piped $rust "download `"$data\store`" $($server.Url) `"$downloads\done.bin`" 4"
    [void](Wait-Rust $finished '^finished Completed ')
    [void]$finished.Process.WaitForExit(10000)
    Stop-RustMidway $data $server.Url "$downloads\single.bin" 1
    Stop-RustMidway $data $server.Url "$downloads\split.bin" 4

    $csharp = Start-CSharp $data
    $tasks = Wait-CSharp $csharp { $_.name -eq 'single.bin' } 'the Rust history'
    $by = @{}
    foreach ($task in $tasks) { $by[$task.name] = $task }
    if ($by.Count -ne 3) { throw "C# sees $($by.Count) of 3 records." }
    if ($by['done.bin'].state -ne 'Completed') { throw "C# sees the finished download as $($by['done.bin'].state)." }
    if ($by['single.bin'].state -ne 'Paused') { throw "C# sees the interrupted download as $($by['single.bin'].state): $($by['single.bin'].message)" }
    # The shared-file layout is new: the C# app asks for a restart rather than guessing.
    if ($by['split.bin'].message -ne 'A committed download part is missing. Restart required.') { throw "C# said of the split download: $($by['split.bin'].message)" }
    Send-CSharp $csharp @{ cmd = 'resume'; task = $by['single.bin'].id } | Out-Null
    [void](Wait-CSharp $csharp { $_.name -eq 'single.bin' -and $_.state -eq 'Completed' } 'the resumed download')
    Assert-Hash "$downloads\single.bin" $server.Sha256
    Assert-Hash "$downloads\done.bin" $server.Sha256
    Stop-Channel $csharp
    Stop-Channel $server.Channel
}

function Test-ExclusiveFolder {
    $data = Join-Path $work 'locked'
    $csharp = Start-CSharp $data
    $second = Start-Piped $rust "open `"$data\store`""
    [void]$second.Process.WaitForExit(30000)
    if ($second.Process.ExitCode -ne 2) { throw "Rust opened a folder the C# engine holds (exit $($second.Process.ExitCode))." }
    Stop-Channel $csharp

    $holder = Start-Piped $rust "hold `"$data\store`""
    [void](Wait-Rust $holder '^open$')
    $late = Start-Piped $sidecar '' @{ SYPHON_SPIKE_DATA = $data; SYPHON_SPIKE_DOWNLOADS = (Join-Path $data 'downloads') }
    $line = Read-Line $late 30000
    if ($line -match '"event":"ready"') { throw 'The C# engine opened a folder Rust holds.' }
    Stop-Channel $late
    Stop-Channel $holder
}

$passed = 0
try {
    foreach ($check in 'Test-CSharpToRust', 'Test-RustToCSharp', 'Test-ExclusiveFolder') {
        try { & $check; $passed++; Write-Output "ok   $check" }
        catch { Write-Output "FAIL $check : $_" }
    }
}
finally {
    foreach ($process in $script:started) { if (-not $process.HasExited) { $process.Kill(); [void]$process.WaitForExit(10000) } }
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
}
Write-Output "$passed/3 interop checks passed"
if ($passed -ne 3) { exit 1 }
