[CmdletBinding()]
param([string]$OutputDirectory, [string]$Version='0.1.0-beta.20', [string]$DependencyRoot, [string]$QtRuntimeDirectory, [string]$VcRuntimeDirectory, [string]$QtSdkDirectory)
$ErrorActionPreference='Stop'
if ($Version -notmatch '^\d+\.\d+\.\d+(-[a-zA-Z0-9.]+)?$') { throw 'Use a valid release version.' }
$taskRoot=Split-Path -Parent $PSScriptRoot
if (-not $OutputDirectory) { $OutputDirectory=Join-Path $taskRoot "artifacts\installer-$Version" }
if (-not $DependencyRoot) { $DependencyRoot=Join-Path $taskRoot '.tools\release-deps\win-x64' }
$taskDotnet=Join-Path $taskRoot '.tools\dotnet\dotnet.exe'
if (-not (Test-Path -LiteralPath $taskDotnet)) { $taskDotnet=(Get-Command dotnet -ErrorAction Stop).Source }
Push-Location $taskRoot
try {
    $DependencyRoot=[IO.Path]::GetFullPath($DependencyRoot)
    $OutputDirectory=[IO.Path]::GetFullPath($OutputDirectory)
    & python packaging/dependencies.py verify --root $DependencyRoot
    if ($LASTEXITCODE -ne 0) { throw 'Import the pinned release dependencies before building. See packaging/README.md.' }
    & python tests/media_runtime_test.py
    if ($LASTEXITCODE -ne 0) { throw 'Media runtime regression checks failed.' }
    & python tests/yt_dlp_build_test.py
    if ($LASTEXITCODE -ne 0) { throw 'Media build regression checks failed.' }
    & python packaging/media_runtime.py (Join-Path $DependencyRoot 'yt-dlp.exe')
    if ($LASTEXITCODE -ne 0) { throw 'The pinned yt-dlp runtime did not pass release checks.' }
    if (-not $QtRuntimeDirectory) {
    $taskBootstrap=Join-Path $DependencyRoot 'MicrosoftEdgeWebview2Setup.exe'
    $taskSignature=Get-AuthenticodeSignature -LiteralPath $taskBootstrap
    if ($taskSignature.Status -ne 'Valid' -or $taskSignature.SignerCertificate.Subject -notmatch 'Microsoft Corporation') { throw 'WebView2 bootstrapper must have a valid Microsoft signature.' }
    if (-not (Test-Path -LiteralPath (Join-Path $taskRoot 'ui/charts/node_modules/esbuild/lib/main.js'))) { throw 'Prepare the frontend dependencies first: npm ci --prefix ui/charts' }
    }
    & python tests/packaging_test.py
    if ($LASTEXITCODE -ne 0) { throw 'Packaging regression checks failed.' }
    $taskWork=Join-Path $taskRoot ('artifacts\installer-work\'+[Guid]::NewGuid().ToString('N'))
    $taskStage=Join-Path $taskWork 'stage'
    $taskCore=Join-Path $taskWork 'core'
    $taskChecker=Join-Path $taskWork 'setup-checker'
    $taskCheckerObj=Join-Path $taskWork 'setup-checker-obj'
    $taskProductionBuild=Join-Path $taskWork 'setup-production'
    $taskProductionObj=Join-Path $taskWork 'setup-production-obj'
    New-Item -ItemType Directory -Force -Path $taskStage,$taskCore | Out-Null
    Write-Host "Fresh build workspace: $taskWork"
    $taskNode=Join-Path $DependencyRoot 'node.exe'
    if ($QtRuntimeDirectory) {
        $taskQt=(Resolve-Path -LiteralPath $QtRuntimeDirectory).Path
        $taskQtApp=Join-Path $taskStage 'app'
        New-Item -ItemType Directory -Path $taskQtApp | Out-Null
        $taskQtFiles=@('qml.exe','Qt6*.dll','opengl32sw.dll','D3Dcompiler_47.dll','platforms','qml','generic','iconengines','imageformats','networkinformation','qmltooling','styles','tls')
        foreach ($taskQtFile in $taskQtFiles) {
            $taskQtItem=Join-Path $taskQt $taskQtFile
            if (Test-Path $taskQtItem) { Copy-Item -Path $taskQtItem -Destination $taskQtApp -Recurse }
        }
        if (-not $VcRuntimeDirectory) {
            $taskVsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
            if (-not (Test-Path -LiteralPath $taskVsWhere)) { throw 'Specify the Visual Studio x64 redistributable CRT directory with -VcRuntimeDirectory.' }
            $taskVs = & $taskVsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
            if (-not $taskVs) { throw 'Specify the Visual Studio x64 redistributable CRT directory with -VcRuntimeDirectory.' }
            $VcRuntimeDirectory = Get-ChildItem "$taskVs/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT" -Directory |
                Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
        }
        if (-not $VcRuntimeDirectory) { throw 'Specify the Visual Studio x64 redistributable CRT directory with -VcRuntimeDirectory.' }
        foreach ($taskCrt in @('msvcp140.dll','msvcp140_1.dll','msvcp140_2.dll','vcruntime140.dll','vcruntime140_1.dll')) {
            $taskDll = Join-Path $VcRuntimeDirectory $taskCrt
            $taskSig = Get-AuthenticodeSignature -LiteralPath $taskDll
            if ($taskSig.Status -ne 'Valid' -or $taskSig.SignerCertificate.Subject -notmatch 'Microsoft Corporation') { throw "Invalid Microsoft CRT signature: $taskCrt" }
            Copy-Item -LiteralPath $taskDll -Destination $taskQtApp
        }
        $taskQtNotices = Join-Path $taskStage 'licenses/qt'
        New-Item -ItemType Directory -Force -Path $taskQtNotices | Out-Null
        if (-not $QtSdkDirectory) { $QtSdkDirectory = $taskQt }
        $taskQtSbom = Join-Path $QtSdkDirectory 'sbom'
        if (-not (Test-Path -LiteralPath $taskQtSbom -PathType Container)) { throw 'Use -QtSdkDirectory to provide the matching Qt SDK and its SPDX notices.' }
        if ($QtSdkDirectory -ne $taskQt) {
            foreach ($taskQtDll in Get-ChildItem -LiteralPath $taskQtApp -Filter 'Qt6*.dll') {
                $taskSdkDll = Join-Path $QtSdkDirectory ('bin/' + $taskQtDll.Name)
                if ((Get-FileHash -LiteralPath $taskSdkDll).Hash -ne (Get-FileHash -LiteralPath $taskQtDll.FullName).Hash) {
                    throw "The deployed Qt binary does not match the supplied SDK: $($taskQtDll.Name)"
                }
            }
        }
        Copy-Item -LiteralPath $taskQtSbom -Destination $taskQtNotices -Recurse
        Get-ChildItem -LiteralPath $taskQtApp -File -Recurse | ForEach-Object {
            $taskRelativeQtFile = $_.FullName.Substring($taskQtApp.Length).TrimStart([char]92, [char]47)
            [pscustomobject]@{ file=$taskRelativeQtFile.Replace('\\','/'); sha256=(Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant() }
        } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $taskQtNotices 'runtime-files.json') -Encoding utf8
        foreach ($taskQtProject in @('Launcher/Launcher.csproj','Bridge/Bridge.csproj')) {
            & $taskDotnet publish "src/Syphon.Arachne/$taskQtProject" -c Release -r win-x64 --self-contained true -p:SyphonPackagedBuild=true "-p:Version=$Version" -p:DebugType=None -o $taskQtApp --nologo
            if ($LASTEXITCODE -ne 0) { throw "$taskQtProject publish failed." }
        }
        Copy-Item src/Syphon.Arachne/*.qml -Destination $taskQtApp
        Copy-Item src/Syphon.Arachne/assets -Destination $taskQtApp -Recurse
    } else {
    & $taskNode ui/desktop/build.mjs
    if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed.' }
    }
    $taskProjects=if ($QtRuntimeDirectory) { @('NativeHost') } else { @('Desktop','NativeHost') }
    foreach ($taskProject in $taskProjects) {
        $taskSubfolder=if ($taskProject -eq 'Desktop') {'app'} else {'host'}
        & $taskDotnet publish "src/Syphon.$taskProject/Syphon.$taskProject.csproj" -p:SyphonPackagedBuild=true -c Release -r win-x64 --self-contained true -p:RestoreLockedMode=true -p:NuGetLockFilePath=packages.win-x64.lock.json "-p:Version=$Version" -p:DebugType=None -o (Join-Path $taskStage $taskSubfolder) --nologo
        if ($LASTEXITCODE -ne 0) { throw "$taskProject publish failed." }
    }
    # Diagnostic commands exist only in this isolated development checker.
    & $taskDotnet build src/Syphon.Setup/Syphon.Setup.csproj -c Release -r win-x64 --self-contained true -p:RestoreLockedMode=true -p:NuGetLockFilePath=packages.win-x64.lock.json -p:EnableSetupDiagnostics=true -p:PublishSingleFile=true "-p:OutputPath=$taskChecker/" "-p:IntermediateOutputPath=$taskCheckerObj/" --nologo
    if ($LASTEXITCODE -ne 0) { throw 'Setup diagnostic checker build failed.' }
    & $taskDotnet (Join-Path $taskChecker 'Syphon.Setup.dll') --self-test
    if ($LASTEXITCODE -ne 0) { throw 'Installer engine checks failed.' }
    # The delivered core is compiled separately with diagnostics explicitly disabled.
    & $taskDotnet publish src/Syphon.Setup/Syphon.Setup.csproj -p:EnableSetupDiagnostics=false "-p:OutputPath=$taskProductionBuild/" "-p:IntermediateOutputPath=$taskProductionObj/" -c Release -r win-x64 --self-contained true -p:RestoreLockedMode=true -p:NuGetLockFilePath=packages.win-x64.lock.json "-p:Version=$Version" -p:DebugType=None -o $taskCore --nologo
    if ($LASTEXITCODE -ne 0) { throw 'Setup publish failed.' }
    & $taskDotnet (Join-Path $taskChecker 'Syphon.Setup.dll') --verify-production (Join-Path $taskProductionBuild 'Syphon.Setup.dll') $taskDotnet (Join-Path $taskWork 'setup-production-checks.txt')
    if ($LASTEXITCODE -ne 0) { throw 'Production installer diagnostic isolation checks failed.' }
    $taskRevision=(& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot identify the source revision.' }
    # Compare actual content. A freshly regenerated but byte-identical frontend
    # can leave a stale Windows index stat and appear modified in porcelain.
    & git diff --quiet
    if ($LASTEXITCODE -gt 1) { throw 'Cannot compare working source content.' }
    $taskWorkingDirty=$LASTEXITCODE -eq 1
    & git diff --cached --quiet
    if ($LASTEXITCODE -gt 1) { throw 'Cannot compare staged source content.' }
    $taskStagedDirty=$LASTEXITCODE -eq 1
    $taskUntracked=@(& git ls-files --others --exclude-standard)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect untracked source files.' }
    $taskDirty=$taskWorkingDirty -or $taskStagedDirty -or $taskUntracked.Count -gt 0
    $taskBuildInputs=[ordered]@{
        version=$Version; architecture='win-x64'; sourceRevision=$taskRevision; sourceDirty=$taskDirty
        dotnetSdk=(& $taskDotnet --version).Trim(); nodeVersion=(& $taskNode --version).Trim()
        pythonVersion=(& python --version); powerShellVersion=$PSVersionTable.PSVersion.ToString()
        zlibVersion=(& python -c 'import zlib;print(zlib.ZLIB_VERSION)')
        frontendLockSha256=if ($QtRuntimeDirectory) { $null } else { (Get-FileHash -LiteralPath (Join-Path $taskRoot 'ui/charts/package-lock.json') -Algorithm SHA256).Hash.ToLowerInvariant() }
        dependencyLockSha256=(Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'dependencies.win-x64.json') -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $taskBuildInputs | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $taskStage 'build-inputs.json') -Encoding utf8
    $taskCoreExe=Join-Path $taskCore 'Syphon.Setup.exe'
    $taskQtFlag=@(if ($QtRuntimeDirectory) { '--qt' })
    & python packaging/prepare-stage.py --version $Version --stage $taskStage --core $taskCoreExe --dependency-root $DependencyRoot @taskQtFlag
    if ($LASTEXITCODE -ne 0) { throw 'Dependency staging failed.' }
    $taskCompression=@(if ($QtRuntimeDirectory) { '--brotli-node'; $taskNode })
    & python packaging/assemble-installer.py @taskCompression --output $OutputDirectory --version $Version --stage $taskStage --core $taskCoreExe @taskQtFlag
    if ($LASTEXITCODE -ne 0) { throw 'Installer assembly failed.' }
    $taskInstallerName=if ($QtRuntimeDirectory) { "Syphon-Qt-Setup-$Version-win-x64.exe" } else { "Syphon-Setup-$Version-win-x64.exe" }
    & $taskDotnet (Join-Path $taskChecker 'Syphon.Setup.dll') --verify-package (Join-Path $taskWork 'package-check') (Join-Path $OutputDirectory $taskInstallerName)
    if ($LASTEXITCODE -ne 0) { throw 'Assembled package verification failed.' }
    Copy-Item -LiteralPath (Join-Path $taskStage 'build-inputs.json') -Destination (Join-Path $OutputDirectory 'build-inputs.json')
} finally { Pop-Location }
