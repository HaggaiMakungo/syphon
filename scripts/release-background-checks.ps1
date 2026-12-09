param([Parameter(Mandatory)][string]$OutputDirectory, [double]$SoakHours = 8)
$ErrorActionPreference = 'Stop'
$taskRoot = Split-Path -Parent $PSScriptRoot
Set-Location $taskRoot
$taskOutput = [IO.Path]::GetFullPath($OutputDirectory)
New-Item -ItemType Directory -Path $taskOutput -Force | Out-Null
$taskDotnet = (Resolve-Path '.tools/dotnet/dotnet.exe').Path
$taskPython = (Get-Command python).Source
$taskNode = (Get-Command node).Source
$taskResults = [Collections.Generic.List[object]]::new()
$taskStarted = [DateTimeOffset]::UtcNow
$taskBuild = Join-Path $taskOutput 'build'
$taskRestoreProps = '-p:CustomAfterMicrosoftCommonProps=' + (Join-Path $PSScriptRoot 'release-stress-restore.props')
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'
$env:QT_QPA_PLATFORM = 'offscreen'
$env:QT_QUICK_BACKEND = 'software'
$env:PYTHONDONTWRITEBYTECODE = '1'
function Save-Status($state, $current) {
    @{ state=$state; current=$current; startedUtc=$taskStarted; updatedUtc=[DateTimeOffset]::UtcNow; pid=$PID; results=@($taskResults.ToArray()) } |
        ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $taskOutput 'status.json') -Encoding utf8
}
function Invoke-Check([string]$Name, [string]$Executable, [string[]]$Arguments, [int]$TimeoutSeconds=1800) {
    if ((Get-PSDrive C).Free -lt 10GB) { throw 'Stopped: less than 10 GiB free disk space.' }
    Save-Status 'running' $Name
    $taskStart = [DateTimeOffset]::UtcNow
    $taskInfo = [Diagnostics.ProcessStartInfo]::new($Executable)
    $taskInfo.WorkingDirectory = $taskRoot
    $taskInfo.UseShellExecute = $false
    $taskInfo.CreateNoWindow = $true
    $taskInfo.RedirectStandardOutput = $true
    $taskInfo.RedirectStandardError = $true
    foreach ($arg in $Arguments) { $taskInfo.ArgumentList.Add($arg) }
    $taskProcess = [Diagnostics.Process]::Start($taskInfo)
    try { $taskProcess.PriorityClass = 'BelowNormal' } catch { }
    $taskOutPath = Join-Path $taskOutput ($Name+'.stdout.log')
    $taskErrPath = Join-Path $taskOutput ($Name+'.stderr.log')
    $taskOut = [IO.File]::Open($taskOutPath, 'Create', 'Write', 'ReadWrite')
    $taskErr = [IO.File]::Open($taskErrPath, 'Create', 'Write', 'ReadWrite')
    $taskOutCopy = $taskProcess.StandardOutput.BaseStream.CopyToAsync($taskOut)
    $taskErrCopy = $taskProcess.StandardError.BaseStream.CopyToAsync($taskErr)
    $taskTimedOut = $false
    while (-not $taskProcess.WaitForExit(5000)) {
        $taskProcess.Refresh()
        @{utc=[DateTimeOffset]::UtcNow; check=$Name; pid=$taskProcess.Id; workingSet=$taskProcess.WorkingSet64; privateBytes=$taskProcess.PrivateMemorySize64; handles=$taskProcess.HandleCount; cpuSeconds=$taskProcess.TotalProcessorTime.TotalSeconds; freeDisk=(Get-PSDrive C).Free} |
            ConvertTo-Json -Compress | Add-Content -LiteralPath (Join-Path $taskOutput 'process-metrics.jsonl')
        if (([DateTimeOffset]::UtcNow-$taskStart).TotalSeconds -gt $TimeoutSeconds -or (Get-PSDrive C).Free -lt 10GB) {
            $taskTimedOut = $true
            $taskProcess.Kill($true)
            $taskProcess.WaitForExit()
        }
    }
    [void]$taskOutCopy.GetAwaiter().GetResult()
    [void]$taskErrCopy.GetAwaiter().GetResult()
    $taskOut.Dispose(); $taskErr.Dispose()
    $taskExit = $taskProcess.ExitCode
    $taskResults.Add(@{name=$Name; exitCode=$taskExit; timedOut=$taskTimedOut; seconds=([DateTimeOffset]::UtcNow-$taskStart).TotalSeconds; stdout=$taskOutPath; stderr=$taskErrPath})
    Save-Status 'running' $Name
    return ($taskExit -eq 0 -and -not $taskTimedOut)
}
try {
    Save-Status 'starting' 'source-record'
    git rev-parse HEAD | Set-Content (Join-Path $taskOutput 'source-revision.txt')
    git status --porcelain=v1 | Set-Content (Join-Path $taskOutput 'source-status.txt')
    $taskSourceFiles = git ls-files --cached --others --exclude-standard src tests packaging extensions scripts global.json Directory.Build.props
    $taskSourceHashes = foreach ($file in $taskSourceFiles) {
        if (Test-Path -LiteralPath $file -PathType Leaf) { @{path=$file; sha256=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash} }
    }
    $taskSourceHashes | ConvertTo-Json | Set-Content (Join-Path $taskOutput 'source-hashes.json')
    $taskJs = @(Get-ChildItem tests -Filter '*.test.mjs' | ForEach-Object {$_.FullName})
    $null = Invoke-Check 'extension-regression' $taskNode (@('--test')+$taskJs)
    $null = Invoke-Check 'python-regression' $taskPython @('-m','unittest','discover','-s','tests','-p','*_test.py')
    $null = Invoke-Check 'qml-regression' 'C:/Qt/6.8.3/msvc2022_64/bin/qmltestrunner.exe' @('-import','src/Syphon.Arachne','-input','src/Syphon.Arachne/tests','-o',((Join-Path $taskOutput 'qml-results.txt')+',txt'))
    $null = Invoke-Check 'dependency-integrity' $taskPython @('packaging/dependencies.py','verify','--root','.tools/release-deps/win-x64')
    $taskEngineBuilt = Invoke-Check 'engine-build' $taskDotnet @('build','tests/Syphon.Engine.Tests/Syphon.Engine.Tests.csproj','-c','Release','--artifacts-path',$taskBuild,$taskRestoreProps,'-m:1','--nologo')
    $taskBridgeBuilt = Invoke-Check 'qt-bridge-build' $taskDotnet @('build','src/Syphon.Arachne/Bridge/Bridge.csproj','-c','Release','--artifacts-path',$taskBuild,$taskRestoreProps,'-m:1','--nologo')
    if ($taskBridgeBuilt) {
        $null = Invoke-Check 'qt-http-regression' $taskPython @('scripts/test-qt-http.py','--bridge',(Join-Path $taskBuild 'bin/Bridge/release/Bridge.dll'),'--output',(Join-Path $taskOutput 'qt-http'))
    }
    if ($taskEngineBuilt) {
        $taskEngine = Join-Path $taskBuild 'bin/Syphon.Engine.Tests/release/Syphon.Engine.Tests.dll'
        $null = Invoke-Check 'engine-regression-large' $taskDotnet @($taskEngine,'--large','--report',(Join-Path $taskOutput 'engine-results.json')) 3600
        foreach ($feature in @('category','first-update-engine','page-video','size','youtube','media','media-tool-security')) {
            $null = Invoke-Check ('engine-'+$feature) $taskDotnet @($taskEngine,('--'+$feature+'-tests'))
        }
    }
    $taskSetupBuilt = Invoke-Check 'setup-checker-build' $taskDotnet @('build','src/Syphon.Setup/Syphon.Setup.csproj','-c','Release','--artifacts-path',$taskBuild,$taskRestoreProps,'-m:1','-p:EnableSetupDiagnostics=true','--nologo')
    if ($taskSetupBuilt) {
        $taskSetup = Get-ChildItem (Join-Path $taskBuild 'bin/Syphon.Setup') -Filter Syphon.Setup.dll -Recurse | Select-Object -First 1
        $null = Invoke-Check 'setup-self-test' $taskDotnet @($taskSetup.FullName,'--self-test')
        $null = Invoke-Check 'setup-update-contract' $taskDotnet @($taskSetup.FullName,'--update-self-test',(Join-Path $taskOutput 'update-error.txt'))
        $taskInstaller = Join-Path $taskRoot 'artifacts/syphon-qt-beta24-ui-polish-rc/Syphon-Qt-Setup-0.1.0-beta.24-win-x64.exe'
        if (Test-Path $taskInstaller) {
            $null = Invoke-Check 'installer-payload-verification' $taskDotnet @($taskSetup.FullName,'--verify-package',(Join-Path $taskOutput 'package-extraction'),$taskInstaller)
        }
    }
    $taskSoakBuilt = Invoke-Check 'soak-build' $taskDotnet @('build','tests/Syphon.ReleaseStress/Syphon.ReleaseStress.csproj','-c','Release','--artifacts-path',$taskBuild,$taskRestoreProps,'-m:1','--nologo')
    if ($taskSoakBuilt) {
        $null = Invoke-Check 'queue-endurance' $taskDotnet @((Join-Path $taskBuild 'bin/Syphon.ReleaseStress/release/Syphon.ReleaseStress.dll'),(Join-Path $taskOutput 'soak'),[string]$SoakHours) ([int]($SoakHours*3600)+600)
    }
    $taskDrift = foreach ($record in $taskSourceHashes) {
        if (-not (Test-Path -LiteralPath $record.path) -or (Get-FileHash -LiteralPath $record.path -Algorithm SHA256).Hash -ne $record.sha256) { $record.path }
    }
    @($taskDrift) | ConvertTo-Json | Set-Content (Join-Path $taskOutput 'source-drift.json')
    Save-Status 'finished' 'review-results'
} catch {
    $_ | Out-String | Set-Content (Join-Path $taskOutput 'runner-error.txt')
    Save-Status 'stopped' $_.Exception.Message
    exit 1
}
