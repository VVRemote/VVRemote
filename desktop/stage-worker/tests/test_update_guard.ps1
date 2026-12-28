# Only use synthetic binaries in a fresh directory. The helper may never restart
# a service whose configured executable does not match that directory.
param([Parameter(Mandatory)][string]$Guard, [string]$Mode = '')
$ErrorActionPreference = 'Stop'
$fixture = @('vv-remote.exe','vv-host-daemon.exe','vv-stage-worker.exe','avcodec-62.dll','avformat-62.dll','unrelated.txt')
if ($Mode) {
    $folder = Join-Path $env:TEMP "vv-update-test-$Mode-$PID"
    New-Item -ItemType Directory -Path $folder | Out-Null
    foreach ($f in $fixture) {
        [IO.File]::WriteAllText((Join-Path $folder $f), "old $f")
    }
    function Invoke-TestGuard([string]$Action) {
        $helper = Start-Process -FilePath $Guard -ArgumentList $Action,$PID -WorkingDirectory $folder -WindowStyle Hidden -PassThru
        if (!$helper.WaitForExit(15000) -or $helper.ExitCode -ne 0) { throw "guard $Action failed" }
    }
    Invoke-TestGuard begin
    foreach ($f in 'vv-remote.exe','avcodec-62.dll','avformat-62.dll','unrelated.txt') {
        [IO.File]::WriteAllText((Join-Path $folder $f), "new $f")
    }
    if ($Mode -eq 'commit') { Invoke-TestGuard finish }
    exit 0
}
$Guard = (Resolve-Path -LiteralPath $Guard).Path
foreach ($test in 'abort','commit') {
    $arguments = @('-NoProfile','-File',('"' + $PSCommandPath + '"'),'-Guard',('"' + $Guard + '"'),'-Mode',$test)
    $trial = Start-Process -FilePath (Get-Command pwsh.exe).Source -ArgumentList $arguments -WindowStyle Hidden -PassThru
    if (!$trial.WaitForExit(35000) -or $trial.ExitCode -ne 0) { throw "trial $test failed" }
    $base = Join-Path $env:TEMP "vv-update-test-$test-$($trial.Id)"
    $deadline = [DateTime]::UtcNow.AddSeconds(12)
    do {
        Start-Sleep -Milliseconds 80
        $files = @(Get-ChildItem -Force -LiteralPath $base)
    } while ($files.Count -ne $fixture.Count -and [DateTime]::UtcNow -lt $deadline)
    if ($files.Count -ne $fixture.Count) { throw ("unexpected recovery files " + ($files.Name -join ', ')) }
    foreach ($f in $fixture) {
        $expect = "old $f"
        if ($f -eq 'unrelated.txt' -or ($test -eq 'commit' -and $f -in 'vv-remote.exe','avcodec-62.dll','avformat-62.dll')) {
            $expect = "new $f"
        }
        $file = Join-Path $base $f
        if ([IO.File]::ReadAllText($file) -ne $expect) { throw "$test failed on $f" }
        Remove-Item -LiteralPath $file
    }
    [IO.Directory]::Delete($base, $false)
    Write-Output "Verified update $test and user file preservation"
}
