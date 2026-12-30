# The browser extensions Syphon's native host lets in: the unpacked copy the
# installer ships (its ID comes from the key in extensions/syphon/manifest.json)
# and any store copies listed in extensions/store-ids.json.

function Get-SyphonUnpackedExtensionId([string]$RepoRoot) {
    $manifest = [IO.File]::ReadAllText((Join-Path $RepoRoot 'extensions\syphon\manifest.json')) | ConvertFrom-Json
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $hash = $sha.ComputeHash([Convert]::FromBase64String($manifest.key))
    } finally {
        $sha.Dispose()
    }
    -join ($hash[0..15] | ForEach-Object { [char](97 + ($_ -shr 4)); [char](97 + ($_ -band 15)) })
}

# Returns the value for NSIS's SYPHON_ALLOWED_ORIGINS, for example
# "chrome-extension://<unpacked>/","chrome-extension://<edge>/","chrome-extension://<opera>/"
function Get-SyphonAllowedOrigins([string]$RepoRoot, [string]$StoreIds = (Join-Path $RepoRoot 'extensions\store-ids.json')) {
    $ids = @(Get-SyphonUnpackedExtensionId $RepoRoot)
    $store = [IO.File]::ReadAllText($StoreIds) | ConvertFrom-Json
    foreach ($name in @('edge', 'opera')) {
        $id = [string]$store.$name
        if ($id -eq '') { continue }
        if ($id -cnotmatch '^[a-p]{32}$') { throw "The $name ID in $StoreIds must be 32 letters from a to p, or empty." }
        $ids += $id
    }
    ($ids | ForEach-Object { "`"chrome-extension://$_/`"" }) -join ','
}
