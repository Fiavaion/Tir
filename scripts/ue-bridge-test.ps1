# End-to-end check of the Unreal file bridge, headless: the PowerShell twin of ue-bridge-test.sh.
# Needs UE 5.8 (D:\Program Files\Epic Games\UE_5.8, or TIR_UE_EXE). Probe project only.
# 1. `tir push` a Recipe into a temporary bridge folder.
# 2. Run the editor with run_bridge.py: it imports the push (height and material layers) onto a texture-patch
#    layer, reads the paint layers back, answers a pull and saves the level to a scratch map.
# 3. Run the editor again with run_reload.py: it reopens that map and checks the layers and heights, answers a
#    pull, rescales the landscape (TIR_RESCALE 2,2,4) and answers another pull.
# 4. Run the editor a third time with run_material.py on two hand-made pushes with a textured material.
# TIR_UE_SCALE=0.25 pushes at that "Size in Unreal"; every pull must still come back at real size.
# Missing UE prints SKIPPED (exit 0; TIR_UE_REQUIRED=1 makes it exit 1). Exit 0 with "bridge test: PASS" only
# when every ack and check agrees and no editor run asserted or crashed.
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Spike = Join-Path $Root 'docs\spikes\ue-headless'
. (Join-Path $PSScriptRoot 'ue-lib.ps1')
Assert-Ue

$work = if ($env:TIR_UE_WORK) { $env:TIR_UE_WORK } else { Join-Path $Root 'ue-test\bridge' }
Remove-Safe $work, (Join-Path $Spike 'Content')
New-Item -ItemType Directory -Force $work | Out-Null
$env:TIR_BRIDGE_DIR = $work
$env:TIR_SAVE_MAP = '/Game/TirScratch/BridgeReload'
$failed = $false
function Fail([string]$msg) { Write-Host "FAILED: $msg"; $script:failed = $true }

try {
    cargo build --release -p tir-cli | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    $tir = Join-Path $Root 'target\release\tir.exe'
    $proj = Join-Path $work 'proj.tir'
    & $tir new $proj --recipe rolling-hills | Out-Null
    $scale = @()
    if ($env:TIR_UE_SCALE) { $scale = @('--scale', $env:TIR_UE_SCALE) }
    & $tir push $proj --res 505 --layer Tir --fit @scale
    & $tir pull --layer Tir --res 505
    $bridge = Join-Path $work 'Tir'
    $env:TIR_BRIDGE = $bridge
    # Real size across X, from the project: a fitted push makes the landscape this size times its size in Unreal.
    $sizeLine = Select-String -Path (Join-Path $proj 'project.toml') -Pattern '^size_m' -Context 0, 1 | Select-Object -First 1
    $real = if ($sizeLine) { [int][double](($sizeLine.Context.PostContext[0] -replace '[ ,]', '')) } else { 0 }
    if ($real -le 0) { throw "no size_m in $proj\project.toml" }

    function Test-RealSize([string]$text, [string]$what) {
        if ($text -notmatch "over $real m") { Fail "$what is not $real m across" }
    }
    function Get-Heights([string]$text) {
        if ($text -match 'heights (-?[0-9.]+)\.\.(-?[0-9.]+) m \(mean (-?[0-9.]+)\)') { return @([double]$Matches[1], [double]$Matches[2], [double]$Matches[3]) }
        return $null
    }

    Invoke-Ue 'run_bridge.py' "$work\ue.log"
    foreach ($f in 'ack.json', 'layer-check.json', 'pull-ack.json') {
        Write-Host "--- $f"
        if (Test-Path "$bridge\$f") { Get-Content "$bridge\$f" } else { Fail "$f was not written" }
    }
    foreach ($f in 'ack.json', 'pull-ack.json', 'layer-check.json') {
        if (-not (Test-JsonOk "$bridge\$f")) { Fail "$bridge\$f is not ok" }
    }
    $before = (& $tir pull-show --layer Tir) -join "`n"
    Write-Host $before
    Test-RealSize $before 'the pull before saving'
    if ($env:TIR_UE_SCALE -and $before -notmatch 'scaled back to real size') { Fail 'the pull before saving is not scaled back to real size' }

    Remove-Item -Force "$bridge\pull-ack.json" -ErrorAction SilentlyContinue
    Remove-Safe "$bridge\pull-reopened"
    $env:TIR_RESCALE = '2,2,4'
    Invoke-Ue 'run_reload.py' "$work\ue-reload.log"
    Write-Host '--- reload-check.json'
    if (Test-Path "$bridge\reload-check.json") { Get-Content "$bridge\reload-check.json" } else { Fail 'reload-check.json was not written' }
    if (-not (Test-JsonOk "$bridge\pull-ack.json")) { Fail 'the rescaled pull was not acknowledged ok' }
    if (-not (Test-Path "$bridge\pull-reopened")) { Fail 'run_reload.py did not answer the rescaled pull' }
    $rescaled = (& $tir pull-show --layer Tir) -join "`n"
    Write-Host $rescaled
    Test-RealSize $rescaled 'the pull after rescaling'
    if ($rescaled -notmatch 'rescaled in Unreal') { Fail 'the pull after rescaling does not say "rescaled in Unreal"' }
    Remove-Safe "$bridge\pull"
    Move-Item "$bridge\pull-reopened" "$bridge\pull"
    $after = (& $tir pull-show --layer Tir) -join "`n"
    Write-Host $after
    Test-RealSize $after 'the pull after reopening'
    $h0 = Get-Heights $before
    $h1 = Get-Heights $after
    if (-not $h0 -or -not $h1 -or ($h0[1] - $h0[0]) -lt 1.0) {
        Fail 'could not compare heights (or the pull before saving was flat)'
    } else {
        for ($i = 0; $i -lt 3; $i++) {
            if ([math]::Abs($h0[$i] - $h1[$i]) -gt 1.0) { Fail "the pull after reopening has heights $($h1 -join ' '), not $($h0 -join ' ') within 1 m" }
        }
    }
    foreach ($k in 'layers_ok', 'heights_ok') {
        if (-not (Test-JsonOk "$bridge\reload-check.json" $k)) { Fail "reload-check.json has no $k true" }
    }

    python "$Spike\make_material_push.py" $bridge
    Invoke-Ue 'run_material.py' "$work\ue-material.log"
    Write-Host '--- material-check.json'
    if (-not (Test-JsonOk "$bridge\material-check.json")) { Fail 'material-check.json is not ok' }

    # The editor must shut down cleanly after every run and not crash after the work is done.
    if (Test-Crash @("$work\ue.log", "$work\ue-reload.log", "$work\ue-material.log")) { Fail 'an editor run asserted or crashed (logs above)' }
} finally {
    Remove-Safe (Join-Path $Spike 'Content')
}
if ($failed) { Write-Host 'bridge test: FAIL'; exit 1 }
Write-Host 'bridge test: PASS'
