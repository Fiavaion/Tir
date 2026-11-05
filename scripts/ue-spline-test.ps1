# Headless check of drawn paths as Unreal Landscape Splines: the PowerShell twin of ue-spline-test.sh.
# Needs UE 5.8 (D:\Program Files\Epic Games\UE_5.8, or TIR_UE_EXE). Probe project only.
# 1. `tir push` into three scratch bridge folders (never Documents\Tir\Bridge): A, the Guided Range Scene (two drawn
#    paths, one renamed with accents) at real size; B, the same at half size with Road meshes; C, the Rolling Hills
#    Recipe (no paths).
# 2. Run the editor with run_splines.py: it imports A, B, C, then A again, and checks the splines after each (see
#    ue-spline-test.sh). It saves the level to a scratch map (/Game only).
# 3. Run the editor again with run_splines_reload.py: it reopens that map and checks A's splines survived.
# 4. Delete the probe project's Content\.
# Exit 0 when both checks pass and no editor run hit an assertion or crashed.
# Usage: scripts\ue-spline-test.ps1 [runs]   (default 1; each run is a full pair of editor sessions)
param([int]$Runs = 1)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Spike = Join-Path $Root 'docs\spikes\ue-headless'
. (Join-Path $PSScriptRoot 'ue-lib.ps1')
Assert-Ue

$work = if ($env:TIR_UE_WORK) { $env:TIR_UE_WORK } else { Join-Path $Root 'ue-test\splines' }
$logs = "$work.logs"
cargo build --release -p tir-cli | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$tir = Join-Path $Root 'target\release\tir.exe'
$crashes = 0
$failedRuns = 0

try {
    for ($run = 1; $run -le $Runs; $run++) {
        Remove-Safe $work, (Join-Path $Spike 'Content')
        New-Item -ItemType Directory -Force $work | Out-Null
        if ($run -eq 1) { Remove-Safe $logs }
        $env:TIR_BRIDGE_DIR = $work
        $env:TIR_SPLINES = $work
        $env:TIR_SAVE_MAP = '/Game/TirScratch/SplineReload'
        Copy-Item -Recurse (Join-Path $Root 'scenes\guided-range.tir') "$work\range.tir"
        Remove-Safe "$work\range.tir\cache"
        # An Irish name with accents: the spline's label in Unreal must keep it.
        $graph = "$work\range.tir\graph.toml"
        $text = [IO.File]::ReadAllText($graph)
        [IO.File]::WriteAllText($graph, $text.Replace('name = "West range"', 'name = "Raon na T' + [char]0xED + 're"'), [Text.UTF8Encoding]::new($false))
        & $tir new "$work\hills.tir" --recipe rolling-hills | Out-Null
        & $tir push "$work\range.tir" --res 505 --layer A --fit --no-layers --scale real | Out-Null
        & $tir push "$work\range.tir" --res 505 --layer B --fit --no-layers --scale 0.5 --road-meshes | Out-Null
        & $tir push "$work\hills.tir" --res 505 --layer C --fit --no-layers | Out-Null
        Invoke-Ue 'run_splines.py' "$work\ue.log"
        Invoke-Ue 'run_splines_reload.py' "$work\ue-reload.log"
        Select-String -Path "$work\ue.log", "$work\ue-reload.log" -Pattern 'TIRSPL push|TIRSPR reload|made [0-9]+ Landscape|STEP FAILED|removed [0-9]+ Tir' |
            ForEach-Object { $l = $_.Line -replace '^.*LogPython: ', ''; $l.Substring(0, [Math]::Min(600, $l.Length)) } |
            Select-Object -Unique | ForEach-Object { Write-Host $_ }
        $ok = $true
        # The top-level verdict (a nested "ok": true must not pass a failed step).
        foreach ($f in 'splines-check', 'splines-reload') {
            if (-not (Test-JsonOk "$work\$f.json")) { Write-Host "FAILED: $f.json is not ok"; $ok = $false }
        }
        if (Test-Crash @("$work\ue.log", "$work\ue-reload.log")) { $crashes++; $ok = $false }
        # Keep every run's editor logs (the work folder is cleared for the next run).
        New-Item -ItemType Directory -Force $logs | Out-Null
        Copy-Item "$work\ue.log" "$logs\run$run.log"
        Copy-Item "$work\ue-reload.log" "$logs\run$run-reload.log"
        Write-Host "run ${run}: $(if ($ok) { 'PASS' } else { 'FAIL' })"
        if (-not $ok) { $failedRuns++ }
    }
} finally {
    Remove-Safe (Join-Path $Spike 'Content')
}
Write-Host "spline check: $Runs run(s), $failedRuns failed, $crashes with a crash or assertion"
if ($failedRuns -gt 0) { exit 1 }
