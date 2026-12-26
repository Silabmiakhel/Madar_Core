$ErrorActionPreference = 'SilentlyContinue'
$projectRoot = (Resolve-Path $PSScriptRoot).Path.TrimEnd('\')
$stopFile = Join-Path $projectRoot 'state\stop'

# Signal the Python launcher first so it can unload the model and stop its children.
Set-Content -LiteralPath $stopFile -Value 'stop' -Encoding ascii
$deadline = (Get-Date).AddSeconds(8)
do {
    $owned = @(Get-CimInstance Win32_Process | Where-Object {
        $_.ExecutablePath -and $_.ExecutablePath.StartsWith($projectRoot + '\', [StringComparison]::OrdinalIgnoreCase) -and
        ($_.Name -eq 'core_control.exe' -or ($_.Name -eq 'python.exe' -and $_.CommandLine -match 'start_core.py|manage.py.*runserver'))
    })
    if ($owned.Count -eq 0) { break }
    Start-Sleep -Milliseconds 300
} while ((Get-Date) -lt $deadline)

# If the launcher has already exited, stop only matching executables inside this project.
foreach ($process in $owned) {
    Stop-Process -Id $process.ProcessId -Force
}
Remove-Item -LiteralPath $stopFile -Force
