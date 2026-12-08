param(
    [string]$Configuration = 'Release'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "src/Syphon.WinUI/bin/$Configuration/net10.0-windows10.0.19041.0/win-x64/Syphon.WinUI.exe"
if (!(Test-Path -LiteralPath $exe)) { throw 'Build src/Syphon.WinUI/Syphon.WinUI.csproj before running this check.' }

$temp = Join-Path ([IO.Path]::GetTempPath()) ('syphon-winui-lifecycle-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $temp | Out-Null
$serverFile = Join-Path $temp 'fixture.py'
$portFile = Join-Path $temp 'port.txt'
$report = Join-Path $temp 'report.txt'
@'
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import sys

class Fixture(BaseHTTPRequestHandler):
    data = b"Syphon WinUI smoke fixture\n"

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("Content-Length", str(len(self.data)))
        self.send_header("Content-Type", "text/plain")
        self.end_headers()

    def do_GET(self):
        self.do_HEAD()
        self.wfile.write(self.data)

with HTTPServer(("127.0.0.1", 0), Fixture) as server:
    Path(sys.argv[1]).write_text(str(server.server_port))
    server.serve_forever()
'@ | Set-Content -LiteralPath $serverFile -Encoding utf8

$server = $null
$app = $null
try {
    $server = Start-Process -FilePath (Get-Command python -ErrorAction Stop).Source -ArgumentList ('"{0}" "{1}"' -f $serverFile, $portFile) -PassThru -WindowStyle Hidden
    for ($i = 0; $i -lt 100 -and !(Test-Path -LiteralPath $portFile); $i++) {
        if ($server.HasExited) { throw 'The loopback fixture exited before reporting a port.' }
        Start-Sleep -Milliseconds 50
    }
    $port = [int](Get-Content -LiteralPath $portFile -Raw)
    $app = Start-Process -FilePath $exe -ArgumentList ('--smoke "{0}" http://127.0.0.1:{1}/fixture.txt' -f $report, $port) -PassThru -WindowStyle Hidden
    if (!$app.WaitForExit(35000)) { throw 'WinUI lifecycle check timed out.' }
    if (!(Test-Path -LiteralPath $report)) { throw "WinUI exited without a report (exit $($app.ExitCode))." }
    $result = Get-Content -LiteralPath $report -Raw
    if ($app.ExitCode -ne 0 -or !$result.StartsWith('PASS ')) { throw $result }
    Write-Output $result
}
finally {
    foreach ($process in @($app, $server)) {
        if ($null -ne $process -and !$process.HasExited) { Stop-Process -Id $process.Id }
    }
    foreach ($file in @($serverFile, $portFile, $report)) {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
    }
    Remove-Item -LiteralPath $temp
}
