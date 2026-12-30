# Checks the extension origins the installer writes into host-settings.json and
# com.syphon.downloads.json, without building an installer: it fills in the two
# JSON lines from tauri/src-tauri/windows/hooks.nsh the way NSIS would.
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'extension-origins.ps1')

$unpacked = 'chrome-extension://laaoobnmccepjhohelgolfeknepaeieb/'
$madeUp = 'abcdefghijklmnopabcdefghijklmnop'
$failures = 0
function Check([string]$name, [bool]$ok) {
    if ($ok) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:failures++ }
}

# The two JSON lines, filled in as NSIS would fill them.
function Render([string]$hooks, [hashtable]$defines) {
    $lines = $hooks -split "`r?`n" | Where-Object { $_ -match "^\s*StrCpy \`$1 '(\{.*\})'\s*$" } | ForEach-Object { [regex]::Match($_, "'(\{.*\})'").Groups[1].Value }
    foreach ($line in $lines) {
        $text = $line.Replace('${MAINBINARYNAME}', 'syphon').Replace('$0', 'C:\\Syphon')
        foreach ($k in $defines.Keys) { $text = $text.Replace('${' + $k + '}', $defines[$k]) }
        $text
    }
}
function Origins([string]$json) {
    $o = $json | ConvertFrom-Json
    if ($o.PSObject.Properties.Name -contains 'allowedOrigins') { @($o.allowedOrigins) } else { @($o.allowed_origins) }
}

$scratch = Join-Path ([IO.Path]::GetTempPath()) ("syphon-origins-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
    $ids = Join-Path $scratch 'store-ids.json'
    $hooks = [IO.File]::ReadAllText((Join-Path $repoRoot 'tauri\src-tauri\windows\hooks.nsh'))

    # The tracked file holds no ID or a valid one.
    $tracked = [IO.File]::ReadAllText((Join-Path $repoRoot 'extensions\store-ids.json')) | ConvertFrom-Json
    foreach ($name in @('edge', 'opera')) { Check "store-ids.json has no $name ID or a valid one" ("$($tracked.$name)" -cmatch '^([a-p]{32})?$') }
    # Every ID in the tracked file is let in, and nothing else is.
    $names = @($tracked.PSObject.Properties.Name)
    $listed = @(Get-SyphonAllowedOrigins -RepoRoot $repoRoot | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim('"') })
    $wanted = @($unpacked) + @($names | ForEach-Object { $tracked.$_ } | Where-Object { $_ } | ForEach-Object { "chrome-extension://$_/" })
    Check 'the tracked file has the edge and opera stores' (($names -join ',') -ceq 'edge,opera')
    Check 'the installer lets in the hand-loaded copy and every tracked store copy' (($listed -join ' ') -ceq ($wanted -join ' '))

    # Empty: the files come out exactly as the installer wrote them before.
    [IO.File]::WriteAllText($ids, '{ "edge": "" }')
    $value = Get-SyphonAllowedOrigins -RepoRoot $repoRoot -StoreIds $ids
    $new = @(Render $hooks @{ SYPHON_ALLOWED_ORIGINS = $value })
    $before = @(Render ('StrCpy $1 ''{"desktopPath":"$0\\${MAINBINARYNAME}.exe","allowedOrigins":["chrome-extension://${SYPHON_EXTENSION_ID}/"]}''' + "`n" + 'StrCpy $1 ''{"name":"com.syphon.downloads","description":"Syphon browser connection","path":"$0\\host\\syphon-host.exe","type":"stdio","allowed_origins":["chrome-extension://${SYPHON_EXTENSION_ID}/"]}''') @{ SYPHON_EXTENSION_ID = 'laaoobnmccepjhohelgolfeknepaeieb' })
    Check 'hooks.nsh writes two JSON files' ($new.Count -eq 2)
    Check 'with no store ID, host-settings.json is unchanged' ($new[0] -ceq $before[0])
    Check 'with no store ID, com.syphon.downloads.json is unchanged' ($new[1] -ceq $before[1])

    # A store ID: both files list both origins.
    [IO.File]::WriteAllText($ids, "{ `"edge`": `"$madeUp`" }")
    $value = Get-SyphonAllowedOrigins -RepoRoot $repoRoot -StoreIds $ids
    $new = @(Render $hooks @{ SYPHON_ALLOWED_ORIGINS = $value })
    foreach ($json in $new) {
        $list = Origins $json
        Check "both origins listed in $(($json | ConvertFrom-Json).PSObject.Properties.Name[0])" (($list.Count -eq 2) -and ($list[0] -ceq $unpacked) -and ($list[1] -ceq "chrome-extension://$madeUp/"))
    }

    # Both stores: all three origins, in order.
    $other = 'ponmlkjihgfedcbaponmlkjihgfedcba'
    [IO.File]::WriteAllText($ids, "{ `"edge`": `"$madeUp`", `"opera`": `"$other`" }")
    $value = Get-SyphonAllowedOrigins -RepoRoot $repoRoot -StoreIds $ids
    foreach ($json in @(Render $hooks @{ SYPHON_ALLOWED_ORIGINS = $value })) {
        Check "all three origins listed in $(($json | ConvertFrom-Json).PSObject.Properties.Name[0])" (((Origins $json) -join ' ') -ceq "$unpacked chrome-extension://$madeUp/ chrome-extension://$other/")
    }

    # A malformed ID stops the build, whichever store it is for.
    foreach ($store in @('edge', 'opera')) { foreach ($bad in @('abc', ($madeUp + 'a'), ($madeUp.Substring(1) + 'q'), $madeUp.ToUpper(), "$madeUp/")) {
        [IO.File]::WriteAllText($ids, "{ `"$store`": `"$bad`" }")
        $threw = $false
        try { Get-SyphonAllowedOrigins -RepoRoot $repoRoot -StoreIds $ids | Out-Null } catch { $threw = $true }
        Check "refuses the $store ID '$bad'" $threw
    } }
} finally {
    Remove-Item -LiteralPath $scratch -Recurse -Force
}

if ($failures) { Write-Host "$failures failed"; exit 1 }
Write-Host 'all passed'
