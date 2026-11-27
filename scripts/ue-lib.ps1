# Shared by the ue-*.ps1 scripts (dot-sourced). The PowerShell twin of ue-lib.sh plus the editor runner.
# Needs $Root and $Spike set first. Probe project only: docs/spikes/ue-headless/TirProbe.uproject.

$script:UePath = if ($env:TIR_UE_EXE) { $env:TIR_UE_EXE } else { 'D:\Program Files\Epic Games\UE_5.8\Engine\Binaries\Win64\UnrealEditor-Cmd.exe' }
if (-not (Test-Path $script:UePath) -and -not $env:TIR_UE_EXE) {
    $alt = 'C:\Program Files\Epic Games\UE_5.8\Engine\Binaries\Win64\UnrealEditor-Cmd.exe'
    if (Test-Path $alt) { $script:UePath = $alt }
}

# UE missing is a SKIP, said in capitals, never "ok": nothing was checked. TIR_UE_REQUIRED=1 makes it a failure.
function Assert-Ue {
    if (-not (Test-Path $script:UePath)) {
        Write-Host "SKIPPED: UE 5.8 not found at $script:UePath (nothing was checked; this is not a pass)"
        if ($env:TIR_UE_REQUIRED) { exit 1 }
        exit 0
    }
}

# The project the editor runs: the probe itself, or a copy of it named by TIR_UE_PROJECT (ue-plugin-test.ps1 runs the
# twins on a copy that has the Tir Bridge plugin). $UeContent is that project's Content folder, which the scripts
# clear. TIR_UE_EXTRA adds editor arguments to every run (e.g. -TirBridgeNoWatch).
$script:UeProject = if ($env:TIR_UE_PROJECT) { $env:TIR_UE_PROJECT } else { Join-Path $Spike 'TirProbe.uproject' }
$script:UeContent = Join-Path (Split-Path $script:UeProject) 'Content'
$script:UeExtra = if ($env:TIR_UE_EXTRA) { @($env:TIR_UE_EXTRA -split ' ' | Where-Object { $_ }) } else { @() }

# Remove a folder only inside the repo's ue-test\ folder or the temp folder (or the probe project's Content\).
# TIR_UE_WORK comes from the environment: a typo there must not delete anything else.
function Remove-Safe([string[]]$Paths) {
    foreach ($p in $Paths) {
        if (-not $p) { throw 'Remove-Safe: empty path' }
        $full = [IO.Path]::GetFullPath($p)
        $ok = $false
        foreach ($base in @((Join-Path $Root 'ue-test'), [IO.Path]::GetTempPath())) {
            $b = [IO.Path]::GetFullPath($base).TrimEnd('\') + '\'
            if ($full.StartsWith($b, [StringComparison]::OrdinalIgnoreCase)) { $ok = $true }
        }
        if ($full -eq [IO.Path]::GetFullPath((Join-Path $Spike 'Content'))) { $ok = $true }
        if (-not $ok) { throw "refusing to delete $full (not under $Root\ue-test\ or a temp folder)" }
        if (Test-Path $full) { Remove-Item -Recurse -Force $full }
    }
}

# One headless editor run of a probe script, stopped after 15 minutes. The crash reporter is off
# (bSendUnattendedBugReports=False) so a crash opens no window. Output goes to $Log.
# -Project: another copy of the probe project (default $UeProject). -Ticking: run the script with
# -ExecCmds="py ..." so the editor keeps ticking and the script quits it itself. -Extra: more editor arguments.
# -NoWait: return the editor process at once (the caller waits with Stop-UeRun).
function Invoke-Ue([string]$Script, [string]$Log, [string]$Project = $script:UeProject, [switch]$Ticking, [string[]]$Extra = @(), [switch]$NoWait) {
    $noCrc = '-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False'
    $exec = if ($Ticking) { "-ExecCmds=`"py $Spike\$Script`"" } else { "-ExecutePythonScript=$Spike\$Script" }
    $ueArgs = @("`"$Project`"", $exec, $noCrc, '-unattended', '-nopause', '-nosplash', '-stdout', '-FullStdOutLogOutput') + $script:UeExtra + $Extra
    $p = Start-Process -FilePath $script:UePath -ArgumentList $ueArgs -RedirectStandardOutput $Log -RedirectStandardError "$Log.err" -PassThru -WindowStyle Hidden
    if ($NoWait) { return $p }
    Stop-UeRun $p $Script
}

# Wait for an editor run (at most $TimeoutMs), then close a crash reporter that names the probe project. Only the
# editor this script started is ever stopped.
function Stop-UeRun($p, [string]$Script, [int]$TimeoutMs = 900000) {
    if (-not $p.WaitForExit($TimeoutMs)) {
        # Only the editor this script started.
        Stop-Process -Id $p.Id -Force
        Write-Host "editor run $Script timed out"
    }
    # A crash reporter that names the probe project is closed; no other process is touched.
    Get-CimInstance Win32_Process -Filter "Name = 'CrashReportClient.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'TirProbe|SplineProbe' } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
}

# True when a log shows an assertion, fatal error or crash.
function Test-Crash([string[]]$Logs) {
    $bad = $false
    foreach ($l in $Logs) {
        if (Test-Path $l) {
            $hits = Select-String -Path $l -Pattern 'Assertion failed|Fatal error|Caught signal|Critical error|SIGSEGV' | Select-Object -First 3
            if ($hits) { $hits | ForEach-Object { Write-Host "$($_.Path): $($_.Line)" }; $bad = $true }
        }
    }
    return $bad
}

# A check file's top-level key must be true (a nested "ok": true must not pass a failed step).
function Test-JsonOk([string]$Path, [string]$Key = 'ok') {
    if (-not (Test-Path $Path)) { return $false }
    try { return ((Get-Content -Raw $Path | ConvertFrom-Json).$Key -eq $true) } catch { return $false }
}
