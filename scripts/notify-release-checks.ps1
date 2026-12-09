param([Parameter(Mandatory)][string]$RunDirectory)
$ErrorActionPreference = 'Stop'
$taskRun = [IO.Path]::GetFullPath($RunDirectory)
$taskStatusPath = Join-Path $taskRun 'status.json'
$taskDeadline = [DateTimeOffset]::UtcNow.AddHours(12)
$taskOutcome = 'The test monitor reached its time limit. Check the saved report.'
while ([DateTimeOffset]::UtcNow -lt $taskDeadline) {
    try {
        $taskStatus = Get-Content -LiteralPath $taskStatusPath -Raw | ConvertFrom-Json
        if ($taskStatus.state -in @('finished','stopped')) {
            $taskFailures = @($taskStatus.results | Where-Object { $_.exitCode -ne 0 -or $_.timedOut })
            $taskOutcome = if ($taskStatus.state -eq 'stopped') { 'The test runner stopped. Review the saved error report.' }
                elseif ($taskFailures.Count) { "Testing finished. $($taskFailures.Count) checks need review." }
                else { 'Testing finished. All scheduled checks passed.' }
            break
        }
        if (-not (Get-Process -Id $taskStatus.pid -ErrorAction SilentlyContinue)) {
            $taskOutcome = 'The test runner exited before recording completion. Review the saved logs.'
            break
        }
    } catch { }
    Start-Sleep -Seconds 30
}
$taskBody = "$taskOutcome Reports: $taskRun"
$taskBody | Set-Content -LiteralPath (Join-Path $taskRun 'completion-notice.txt') -Encoding utf8
try {
    $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $null = [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime]
    $taskXml = [Windows.Data.Xml.Dom.XmlDocument]::new()
    $taskEscaped = [Security.SecurityElement]::Escape($taskBody)
    $taskXml.LoadXml("<toast><visual><binding template='ToastGeneric'><text>Syphon stress tests</text><text>$taskEscaped</text></binding></visual></toast>")
    $taskToast = [Windows.UI.Notifications.ToastNotification]::new($taskXml)
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Microsoft.Windows.PowerShell').Show($taskToast)
    'Windows toast submitted' | Add-Content (Join-Path $taskRun 'completion-notice.txt')
} catch {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    $taskIcon = [Windows.Forms.NotifyIcon]::new()
    $taskIcon.Icon = [Drawing.SystemIcons]::Information
    $taskIcon.Visible = $true
    $taskIcon.ShowBalloonTip(30000, 'Syphon stress tests', $taskOutcome, [Windows.Forms.ToolTipIcon]::Info)
    Start-Sleep -Seconds 40
    $taskIcon.Dispose()
    'Windows tray notification submitted' | Add-Content (Join-Path $taskRun 'completion-notice.txt')
}
