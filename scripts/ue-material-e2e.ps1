# End to end: a real Scene pushed with the starter landscape material, imported into Unreal 5.8 headless, checked,
# and rendered to PNGs. The PowerShell twin of ue-material-e2e.sh. Logged, not gating.
# Needs UE 5.8 (D:\Program Files\Epic Games\UE_5.8, or TIR_UE_EXE). Probe project only.
# 1. `tir push <scene> --starter-material --fit` into a scratch bridge folder (never Documents\Tir\Bridge).
# 2. One editor run (-ExecCmds, so the editor ticks) of run_material_e2e.py on the probe project: imports the push
#    twice, checks heights, paint layers, the material instance and its parent, textures and the ack; then renders
#    six views into <out>\{textured,flat}-{overview,mid,closeup}.png.
# 3. Delete the probe project's Content\.
# Usage: scripts\ue-material-e2e.ps1 [scene.tir]   (default scenes\river-gorge.tir)
# Env: TIR_E2E_OUT (default ue-test\material-e2e), TIR_E2E_SUN=0 keeps the level's own sun angle, TIR_E2E_SCALE
#      pushes at that "Size in Unreal" (`tir push --scale`).
# Exit 0 when every check in e2e-check.json passed, all six views rendered and the editor did not assert or crash;
# look at the PNGs yourself.
param([string]$Scene = '')
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Spike = Join-Path $Root 'docs\spikes\ue-headless'
. (Join-Path $PSScriptRoot 'ue-lib.ps1')
Assert-Ue

if (-not $Scene) { $Scene = Join-Path $Root 'scenes\river-gorge.tir' }
$out = if ($env:TIR_E2E_OUT) { $env:TIR_E2E_OUT } else { Join-Path $Root 'ue-test\material-e2e' }
Remove-Safe $out, (Join-Path $Spike 'Content')
New-Item -ItemType Directory -Force $out | Out-Null
$env:TIR_E2E_OUT = $out
if (-not $env:TIR_E2E_SUN) { $env:TIR_E2E_SUN = '1' }
$env:TIR_BRIDGE_DIR = Join-Path $out 'bridge'
$env:TIR_BRIDGE = Join-Path $out 'bridge\Tir'
$code = 1
try {
    $t0 = Get-Date
    cargo build --release -p tir-cli | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    $scale = @()
    if ($env:TIR_E2E_SCALE) { $scale = @("--scale=$($env:TIR_E2E_SCALE)") }
    & (Join-Path $Root 'target\release\tir.exe') push $Scene --starter-material --fit @scale
    Write-Host "push: $([int]((Get-Date) - $t0).TotalSeconds) s"
    $t1 = Get-Date
    # -ExecCmds keeps the editor running so the script can tick it; the script quits the editor itself.
    Invoke-Ue 'run_material_e2e.py' "$out\ue.log" -Ticking
    Write-Host "editor: $([int]((Get-Date) - $t1).TotalSeconds) s (log: $out\ue.log)"
    Select-String -Path "$out\ue.log" -Pattern 'TIRE2E (load|wrote|switched|light|render failed|failed|done)|\[tir\] (WARNING|STEP FAILED)' |
        ForEach-Object { $l = $_.Line -replace '^.*LogPython: ', ''; $l.Substring(0, [Math]::Min(300, $l.Length)) } |
        Select-Object -Unique | ForEach-Object { Write-Host $_ }
    # A weight texture the landscape merged before it had any mips paints nothing (seen with a warm DDC).
    Select-String -Path "$out\ue.log" -Pattern 'Weight_.* contains no miplevels' | ForEach-Object { $_.Line -replace '^.*LogTexture: ', '' } |
        Select-Object -Unique | ForEach-Object { Write-Host $_ }
    # A base material that does not compile renders with the default material; show why.
    Select-String -Path "$out\ue.log" -Pattern 'Failed to compile Material|M_TirLandscape.*(error|warning)' | Select-Object -First 20 |
        ForEach-Object { Write-Host $_.Line }
    Write-Host "--- checks ($out\e2e-check.json)"
    $ok = $false
    if (Test-Path "$out\e2e-check.json") {
        $d = Get-Content -Raw "$out\e2e-check.json" | ConvertFrom-Json
        foreach ($p in $d.checks.PSObject.Properties) { Write-Host ('  {0,-4} {1}' -f $(if ($p.Value) { 'ok' } else { 'FAIL' }), $p.Name) }
        Write-Host "  heights: mean $($d.height_mean_abs_diff_m) m, max $($d.height_max_abs_diff_m) m off the push"
        Write-Host "  material: $($d.landscape_material) (parent $($d.instance_parent))"
        Write-Host "  base material: $($d.base_ps_instructions) pixel-shader instructions, $($d.base_texture_samples) texture samples"
        Write-Host "  size in Unreal: $($d.size_in_unreal) x, landscape $($d.landscape_extent_m) m"
        foreach ($w in @($d.ack_warnings)) { if ($w) { Write-Host "  ack warning: $w" } }
        $images = @($d.images | Where-Object { $_ })
        Write-Host "  images: $($images -join ', ')"
        if ($d.error) { Write-Host $d.error }
        if ($images.Count -lt 6) { Write-Host '  FAIL six rendered views (the editor stopped before rendering; see the log)' }
        $ok = ($d.ok -eq $true) -and ($images.Count -ge 6)
    } else {
        Write-Host '  FAIL e2e-check.json was not written'
    }
    if (Test-Crash @("$out\ue.log")) { Write-Host "FAILED: the editor asserted or crashed (log: $out\ue.log)"; $ok = $false }
    $code = if ($ok) { 0 } else { 1 }
} finally {
    Remove-Safe (Join-Path $Spike 'Content')
}
exit $code
