param([string]$Fixture)

# Exercise PowerShell's redirected pipes, never the SudoVDA installer body.
# Inventory, device presence, elevation and reboot are entirely simulated.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../../../..')).Path
$driver = Join-Path $root 'server/Vibepollo/src_assets/windows/drivers/sudovda/install.ps1'
$hooks = Join-Path $root 'desktop/src-tauri/nsis-hooks.nsh'
$marker = 'VV-NSIS-' + [char]0x6D4B + [char]0x8BD5

if ($Fixture) {
    $tokens = $null
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile($driver, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw 'The SudoVDA setup script did not parse.' }
    $InstallerBestEffort = $true
    $ReportInstallerStatus = $true
    $scriptDir = $PSScriptRoot
    $functions = @('Invoke-Process', 'ConvertTo-ProcessArgumentString', 'Invoke-DriverInstallSafetyCommand',
        'ConvertFrom-DriverInstallSafetyInventoryResult', 'Get-SudoVdaSetupStatus', 'Invoke-DriverStep')
    foreach ($stmt in $ast.EndBlock.Statements) {
        if (($stmt -is [Management.Automation.Language.FunctionDefinitionAst] -and $stmt.Name -in $functions) -or
            $stmt.Extent.Text.StartsWith('$script:driverOutputEncoding =') -or
            $stmt.Extent.Text.StartsWith('if ($InstallerBestEffort -and [Console]::IsOutputRedirected)')) {
            . ([scriptblock]::Create($stmt.Extent.Text))
        }
    }
    if (![Console]::IsOutputRedirected -or [Console]::OutputEncoding.CodePage -ne 1200) {
        throw 'Expected the same UTF-16 pipe as the installer.'
    }
    if ($Fixture -eq 'inventory') {
        $payload = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('{"Packages":[],"Devices":[]}'))
        $query = '[Console]::Out.WriteLine("DRIVER_INSTALL_SAFETY_INVENTORY:' + $payload + '");exit 0'
        $record = Invoke-DriverInstallSafetyCommand -ScriptText $query -TimeoutSeconds 10
        $inventory = ConvertFrom-DriverInstallSafetyInventoryResult -OutputText $record
        if ($inventory.Packages.Count -or $inventory.Devices.Count) { throw 'Inventory read incorrectly.' }
        [Console]::Out.WriteLine($marker)
        exit 0
    }

    $script:polls = 0
    function Start-Sleep { param($Milliseconds) }
    function Test-SudoVdaInterface {
        $script:polls++
        return $Fixture -eq 'retained' -and $script:polls -gt 1
    }
    function Test-SafeDriverInstall {
        param($InfPath, $CatalogPath, $HardwareId)
        if ($Fixture -eq 'rejected') { throw 'Rejected fixture' }
        return $false
    }
    function Invoke-Process {
        param($FilePath, $ArgumentList, $TimeoutSeconds)
        return [pscustomobject]@{ ExitCode = 3010; TimedOut = $false; StdOut = ''; StdErr = '' }
    }
    if ($Fixture -eq 'reboot') { Invoke-DriverStep -FilePath fixture -Description fixture }
    $script:driverProbeTimedOut = $Fixture -eq 'timeout'
    $guard = @($ast.EndBlock.Statements | Where-Object { $_.Extent.Text.Contains('Test-SafeDriverInstall -InfPath') })
    if ($guard.Count -ne 1) { throw 'Unexpected guard structure.' }
    [Console]::Out.WriteLine($marker)
    . ([scriptblock]::Create($guard[0].Extent.Text))
    throw 'A rejected or retained driver must not enter installation.'
}

$source = [IO.File]::ReadAllText($hooks)
if (!$source.Contains('-InstallerBestEffort -ReportInstallerStatus') -or
    $source -match '(?mi)^\s*nsExec::ExecToLog.*install\.ps1' -or
    $source.IndexOf('finish $VVUpdatePid') -gt $source.IndexOf('MessageBox MB_OK|MB_ICONEXCLAMATION "$VVDriverNotice"')) {
    throw 'SudoVDA status must use a localized notice after the update guard.'
}
foreach ($name in 'Installing', 'Admin', 'Ready', 'Failed', 'Restart', 'Inactive') {
    foreach ($language in '1033', '2052') {
        if (!$source.Contains("LangString VVDriver$name $language ")) { throw "Missing $name in $language." }
    }
}
$expected = [ordered]@{inventory=0; retained=0; missing=2; rejected=1; reboot=3010; timeout=1460}
foreach ($entry in $expected.GetEnumerator()) {
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = (Get-Process -Id $PID).Path
    $info.Arguments = '-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" -Fixture ' + $entry.Key
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.Encoding]::Unicode
    $child = [Diagnostics.Process]::Start($info)
    try {
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        if (!$child.WaitForExit(20000)) { $child.Kill(); throw 'Timed out waiting for the isolated fixture.' }
        if ($child.ExitCode -ne $entry.Value -or !$stdout.Result.Contains($marker)) {
            throw "Fixture $($entry.Key) returned $($child.ExitCode), expected $($entry.Value). $($stderr.Result)"
        }
    } finally { $child.Dispose() }
}
Write-Output "PowerShell $($PSVersionTable.PSVersion) passed six SudoVDA pipe and status cases."
