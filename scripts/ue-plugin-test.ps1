# Headless check of the Tir Bridge editor plugin (unreal/TirBridge). Needs UE 5.8 (D:\Program Files\Epic Games\UE_5.8,
# or TIR_UE_EXE) and Visual Studio's C++ tools. Probe project only, and only a copy of it: nothing in docs/ changes.
# 1. Build the plugin with RunUAT BuildPlugin into ue-test\plugin\TirBridgePkg (log: build.log). Warnings from the
#    plugin's own sources are listed and fail the run.
# 2. Copy the probe project (without Content, Saved, Intermediate, DerivedDataCache) to ue-test\plugin\TirProbe and
#    put the built plugin in its Plugins folder.
# 3. `tir push` Rolling Hills (with a Foliage Scatter planting its Surface Colour's woods, as the wooded starter
#    Scenes have) with --fit into a scratch bridge folder (TIR_HOME and TIR_BRIDGE_DIR both point into
#    ue-test\plugin, never Documents\Tir), and `tir pull`.
# 4. Run the editor on the copy with run_plugin.py (-TirBridgeNoWatch: the script drives the plugin's steps itself).
#    It imports the push through the plugin, checks the paint layers against the weightmaps, the ground heights
#    before and after, the patch actor, the size tags and a pull, and saves the level under /Game/TirScratch.
# 5. `tir pull-show` must decode the plugin's pull at the project's real size with some relief.
# 6. The Python bridge's own spline and material end-to-end checks (ue-spline-test.ps1, ue-material-e2e.ps1), run
#    through the plugin's C++ ports on the copy (TIR_VIA_PLUGIN=1).
# 7. Live: the watcher ON in a ticking editor (run_plugin_live.py). The flag heartbeat and tir_bridge.py standing
#    aside; Rolling Hills pushed while it runs (its woods bundle: its layers left out and reported while the set-up's
#    slots are empty or guessed, then placed from the slots by Rebuild foliage and a re-push), then the same terrain
#    with a Foliage Scatter (make_foliage_project.py): instances per layer == instances.bin, placement, sink, size,
#    tilt and yaw sign against the format and the slots, the mesh picked by weight, an artist's mesh choice in
#    /Game/Tir/TirSetup surviving Rebuild foliage and a re-push, an engine skinned asset placed as instanced skinned
#    meshes (reported untested when none loads), density maps, the level saved under /Game/TirScratch.
# 8. Set-up (run_plugin_setup.py, -TirBridgeNoWatch): on probe content under /Game/Fab, the first push's folder search
#    (guesses in the right slots, the decoy nowhere, a checked slot untouched), no window in the unattended run (the
#    layers logged), the project settings check and Fix (a probe DefaultEngine.ini whose every line must survive;
#    restored afterwards), Apply to level without a push and with the push folder gone, a separate set-up for the
#    landscape, and decided slots (Use these through use_setup_choices: none as a choice, a slot decided meanwhile
#    skipped, the next push asking nothing).
# TIR_PLUGIN_STAGES=splines,material,setup,live picks the stages after 5 (default all).
# Missing UE prints SKIPPED (exit 0; TIR_UE_REQUIRED=1 makes it exit 1). Exit 0 with "plugin test: PASS" only when
# the build, every check and the ack agree and no editor run asserted or crashed. TIR_PLUGIN_SKIP_BUILD=1 reuses
# the last build in ue-test\plugin\TirBridgePkg.
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Spike = Join-Path $Root 'docs\spikes\ue-headless'
. (Join-Path $PSScriptRoot 'ue-lib.ps1')
Assert-Ue

$work = if ($env:TIR_UE_WORK) { $env:TIR_UE_WORK } else { Join-Path $Root 'ue-test\plugin' }
$pkg = Join-Path $work 'TirBridgePkg'
$probe = Join-Path $work 'TirProbe'
$bridgeRoot = Join-Path $work 'bridge'
$failed = $false
$standIn = $false
function Fail([string]$msg) { Write-Host "FAILED: $msg"; $script:failed = $true }

# ...\Engine\Binaries\Win64\UnrealEditor-Cmd.exe -> ...\Engine\Build\BatchFiles\RunUAT.bat
$uat = Join-Path (Split-Path (Split-Path (Split-Path $script:UePath))) 'Build\BatchFiles\RunUAT.bat'
New-Item -ItemType Directory -Force $work | Out-Null
if (-not $env:TIR_PLUGIN_SKIP_BUILD) {
    Remove-Safe $pkg
    # UnrealBuildTool reads SwarmInterface.Build.cs, which stops the build when the .NET Framework SDK (4.6+) is
    # missing, although nothing of it is compiled or linked into a plugin. Without the SDK, point UE_SDKS_ROOT (this
    # process only) at a stand-in in ue-test\ holding an empty mscoree.h. The real fix: Visual Studio Installer >
    # Individual components > ".NET Framework 4.8 SDK".
    $netfx = (Test-Path 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Microsoft SDKs\NETFXSDK') -or (Test-Path 'HKLM:\SOFTWARE\Microsoft\Microsoft SDKs\NETFXSDK')
    if (-not $netfx -and -not $env:UE_SDKS_ROOT) {
        $stand = Join-Path $Root 'ue-test\autosdk'
        $inc = Join-Path $stand 'HostWin64\Win64\Windows Kits\NETFXSDK\4.6.2\Include\um'
        New-Item -ItemType Directory -Force $inc, (Join-Path $stand 'HostWin64\Win64\Windows Kits\NETFXSDK\4.6.2\lib\um\x64') | Out-Null
        Set-Content (Join-Path $inc 'mscoree.h') '// Stand-in so UnrealBuildTool can read SwarmInterface.Build.cs; nothing includes it.'
        $env:UE_SDKS_ROOT = $stand
        $standIn = $true
        Write-Host "no .NET Framework SDK: building with the stand-in in $stand (see docs/ue/plugin.md)"
    }
    Write-Host "building the plugin (log: $work\build.log)"
    & $uat BuildPlugin "-Plugin=$Root\unreal\TirBridge\TirBridge.uplugin" "-Package=$pkg" -TargetPlatforms=Win64 *> "$work\build.log"
    if ($standIn) { Remove-Item Env:UE_SDKS_ROOT }
    if ($LASTEXITCODE -ne 0) {
        Select-String -Path "$work\build.log" -Pattern 'error' | Select-Object -First 20 | ForEach-Object { Write-Host $_.Line }
        Write-Host 'FAILED: the plugin did not build'
        Write-Host 'plugin test: FAIL'
        exit 1
    }
}
# Warnings from the plugin's own sources (UBT runs at the engine's default warning level).
$warn = Select-String -Path "$work\build.log" -Pattern 'TirBridge[\\/].*: warning' -ErrorAction SilentlyContinue
if ($warn) { $warn | Select-Object -First 20 | ForEach-Object { Write-Host $_.Line }; Fail 'the plugin built with warnings' }
if (-not (Test-Path "$pkg\Binaries\Win64\UnrealEditor-TirBridge.dll")) { Fail "no plugin binary in $pkg"; Write-Host 'plugin test: FAIL'; exit 1 }

# A fresh copy of the probe project with the plugin in it.
Remove-Safe $probe, $bridgeRoot, (Join-Path $work 'home')
New-Item -ItemType Directory -Force $probe, "$probe\Plugins" | Out-Null
Copy-Item "$Spike\TirProbe.uproject" $probe
Copy-Item -Recurse "$Spike\Config" "$probe\Config"
robocopy $pkg "$probe\Plugins\TirBridge" /E /XD HostProject Intermediate /NJH /NJS /NP /NFL /NDL | Out-Null
if ($LASTEXITCODE -ge 8) { throw "copying the plugin into $probe failed" }

$env:TIR_HOME = Join-Path $work 'home'
$env:TIR_BRIDGE_DIR = $bridgeRoot
$env:TIR_SAVE_MAP = '/Game/TirScratch/PluginTest'
New-Item -ItemType Directory -Force $env:TIR_HOME, $bridgeRoot | Out-Null

cargo build --release -p tir-cli | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$tir = Join-Path $Root 'target\release\tir.exe'
$proj = Join-Path $work 'proj.tir'
Remove-Safe $proj
& $tir new $proj --recipe rolling-hills | Out-Null
python "$Spike\make_foliage_project.py" $proj --woods | Out-Null
& $tir push $proj --res 505 --layer Tir --fit
& $tir pull --layer Tir --res 505
$bridge = Join-Path $bridgeRoot 'Tir'
$env:TIR_BRIDGE = $bridge
$sizeLine = Select-String -Path (Join-Path $proj 'project.toml') -Pattern '^size_m' -Context 0, 1 | Select-Object -First 1
$real = if ($sizeLine) { [int][double](($sizeLine.Context.PostContext[0] -replace '[ ,]', '')) } else { 0 }
if ($real -le 0) { throw "no size_m in $proj\project.toml" }

Invoke-Ue 'run_plugin.py' "$work\ue.log" -Project "$probe\TirProbe.uproject" -Extra @('-TirBridgeNoWatch')
Select-String -Path "$work\ue.log" -Pattern 'TIRPL (ack|pull|check|heights)|LogTirBridge: .*(FAILED|WARNING|STEP)' |
    ForEach-Object { $l = $_.Line -replace '^.*?(TIRPL|LogTirBridge)', '$1'; $l.Substring(0, [Math]::Min(400, $l.Length)) } |
    Select-Object -Unique | ForEach-Object { Write-Host $_ }
if (-not (Select-String -Path "$work\ue.log" -Pattern 'LogTirBridge' -Quiet)) { Fail 'the plugin wrote nothing to the log (did it load?)' }
foreach ($f in 'ack.json', 'pull-ack.json', 'plugin-check.json') {
    if (-not (Test-JsonOk "$bridge\$f")) { Fail "$bridge\$f is not ok" }
}
if (Test-Path "$bridge\plugin-check.json") {
    $c = Get-Content -Raw "$bridge\plugin-check.json" | ConvertFrom-Json
    Write-Host "--- plugin-check.json: ok=$($c.ok) layers=$($c.layer_check.ok) material=$($c.layer_check.material) heights_changed=$($c.heights_changed) relief=$($c.heights_relief_m) m patch=$($c.patch_actor) tags=$($c.size_tags -join ' ') saved=$($c.saved_map)"
    if ($c.error) { Write-Host $c.error }
}
$show = (& $tir pull-show --layer Tir) -join "`n"
Write-Host $show
if ($show -notmatch "over $real m") { Fail "the plugin's pull is not $real m across" }
if ($show -match 'heights (-?[0-9.]+)\.\.(-?[0-9.]+) m') {
    if (([double]$Matches[2] - [double]$Matches[1]) -lt 1.0) { Fail 'the plugin pulled a flat landscape' }
} else { Fail 'pull-show printed no heights' }
if (-not (Test-Path "$probe\Content\TirScratch\PluginTest.umap")) { Fail 'the level was not saved under /Game/TirScratch' }
if (Test-Crash @("$work\ue.log")) { Fail 'the editor asserted or crashed (log above)' }

# The Python bridge's own end-to-end checks, run through the plugin's C++ material and spline ports
# (TIR_VIA_PLUGIN: docs/spikes/ue-headless/plugin_shim.py), on the plugin's probe copy.
function Invoke-Twin([string]$Name, [hashtable]$Env) {
    Remove-Safe "$probe\Content"
    $saved = @{}
    $Env['TIR_VIA_PLUGIN'] = '1'
    $Env['TIR_UE_PROJECT'] = "$probe\TirProbe.uproject"
    $Env['TIR_UE_EXTRA'] = '-TirBridgeNoWatch'
    foreach ($k in $Env.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $Env[$k]) }
    try {
        pwsh -NoProfile -File (Join-Path $PSScriptRoot $Name) *> "$work\$Name.txt"
        $code = $LASTEXITCODE
    } finally {
        foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
    }
    Get-Content "$work\$Name.txt" | Select-String -Pattern 'run \d|spline check|^\s+(ok|FAIL) |FAILED|TIRPLUGIN|exit' | Select-Object -Unique -First 40 |
        ForEach-Object { Write-Host "  $($_.Line)" }
    if ($code -ne 0) { Fail "$Name through the plugin (log: $work\$Name.txt)" } else { Write-Host "$Name through the plugin: PASS" }
}
$stages = if ($env:TIR_PLUGIN_STAGES) { $env:TIR_PLUGIN_STAGES -split ',' } else { @('splines', 'material', 'setup', 'live') }
if ($stages -contains 'splines') { Invoke-Twin 'ue-spline-test.ps1' @{ TIR_UE_WORK = (Join-Path $work 'splines') } }
if ($stages -contains 'material') { Invoke-Twin 'ue-material-e2e.ps1' @{ TIR_E2E_OUT = (Join-Path $work 'material-e2e') } }

# Set-up: the folder search, the window, the project settings check and Fix, Apply to level, a separate set-up, on a
# push of its own into the Setup layer folder.
if ($stages -contains 'setup') {
    Remove-Safe "$probe\Content"
    $ini = "$probe\Config\DefaultEngine.ini"
    $env:TIR_BRIDGE_DIR = $bridgeRoot
    & $tir push $proj --res 505 --layer Setup --fit | Select-String 'push \d' | ForEach-Object { Write-Host "setup: $($_.Line)" }
    $setupDir = Join-Path $bridgeRoot 'Setup'
    $env:TIR_BRIDGE = $setupDir
    try {
        Invoke-Ue 'run_plugin_setup.py' "$work\ue-setup.log" -Project "$probe\TirProbe.uproject" -Extra @('-TirBridgeNoWatch')
    } finally {
        # The stages after this one run with the probe's own settings.
        Copy-Item "$Spike\Config\DefaultEngine.ini" $ini -Force
        $env:TIR_BRIDGE = $bridge
    }
    Select-String -Path "$work\ue-setup.log" -Pattern 'TIRSETUP (check|failed)' |
        ForEach-Object { $l = $_.Line -replace '^.*?TIRSETUP', 'TIRSETUP'; $l.Substring(0, [Math]::Min(400, $l.Length)) } | ForEach-Object { Write-Host $_ }
    if (Test-Path "$setupDir\setup-check.json") {
        $c = Get-Content -Raw "$setupDir\setup-check.json" | ConvertFrom-Json
        foreach ($u in $c.untested) { Write-Host "  UNTESTED: $u" }
        if ($c.error) { Write-Host $c.error }
    }
    if (-not (Test-JsonOk "$setupDir\setup-check.json")) { Fail "the set-up check (log: $work\ue-setup.log)" }
    if (Test-Crash @("$work\ue-setup.log")) { Fail 'the set-up editor run asserted or crashed (log above)' }
}

# Live: the watcher ON in a ticking editor; pushes are dropped into the bridge folder while it runs
# (docs/spikes/ue-headless/run_plugin_live.py drives the stages and quits the editor).
if ($stages -contains 'live') {
    Remove-Safe "$probe\Content", (Join-Path $work 'live')
    $live = Join-Path $work 'live'
    New-Item -ItemType Directory -Force $live | Out-Null
    $fol = Join-Path $work 'foliage.tir'
    Remove-Safe $fol
    & $tir new $fol --recipe rolling-hills | Out-Null
    python "$Spike\make_foliage_project.py" $fol
    $pines = Join-Path $work 'pines.tir'
    Remove-Safe $pines
    & $tir new $pines --recipe rolling-hills | Out-Null
    python "$Spike\make_foliage_project.py" $pines --pines-only
    $env:TIR_BRIDGE_DIR = $live
    $env:TIR_BRIDGE_SRC = Join-Path $Root 'crates\tir-ue\src'
    $env:TIR_SAVE_MAP = '/Game/TirScratch/LiveTest'
    $p = Invoke-Ue 'run_plugin_live.py' "$work\ue-live.log" -Project "$probe\TirProbe.uproject" -Ticking -NoWait
    $deadline = (Get-Date).AddMinutes(40)
    $pushed = 0
    # The pushes the live script asks for, in order: the ground; foliage (plugin); foliage again (Python bridge, after
    # the toggle); Pines only (plugin again, a layer removed); foliage at Size in Unreal 0.5.
    $plan = @(
        @{ p = $proj; a = @() }, @{ p = $fol; a = @() }, @{ p = $fol; a = @() }, @{ p = $pines; a = @() }, @{ p = $fol; a = @('--scale', '0.5') }
    )
    while (-not $p.HasExited -and (Get-Date) -lt $deadline -and $pushed -lt $plan.Count) {
        $ready = $null
        try { $ready = (Get-Content -Raw "$live\live-ready.json" -ErrorAction Stop | ConvertFrom-Json).stage } catch { }
        if ($ready -eq $pushed + 1) {
            $what = $plan[$pushed]
            $extra = $what.a
            & $tir push $what.p --res 505 --layer Tir --fit @extra | Select-String 'push \d|foliage' | ForEach-Object { Write-Host "live: $($_.Line)" }
            $pushed++
        } else { Start-Sleep -Seconds 2 }
    }
    Stop-UeRun $p 'run_plugin_live.py' ([int][Math]::Max(1000, ($deadline - (Get-Date)).TotalMilliseconds))
    Select-String -Path "$work\ue-live.log" -Pattern 'TIRLIVE (phase|check|failed|ready)' | ForEach-Object { $l = $_.Line -replace '^.*?TIRLIVE', 'TIRLIVE'; $l.Substring(0, [Math]::Min(500, $l.Length)) } |
        ForEach-Object { Write-Host $_ }
    if (Test-Path "$live\live-check.json") {
        $c = Get-Content -Raw "$live\live-check.json" | ConvertFrom-Json
        foreach ($k in $c.checks.PSObject.Properties) { Write-Host ('  {0,-4} {1}' -f $(if ($k.Value) { 'ok' } else { 'FAIL' }), $k.Name) }
        foreach ($k in $c.counts.PSObject.Properties) { Write-Host "  $($k.Name): instances.bin $($k.Value.instances_bin), placed $($k.Value.ism)" }
        if ($c.placement) { Write-Host "  placement: $($c.placement | ConvertTo-Json -Compress)" }
        if ($c.skinned_asset) { Write-Host "  skinned asset: $($c.skinned_asset)" }
        foreach ($u in $c.untested) { Write-Host "  UNTESTED: $u" }
        if ($c.error) { Write-Host $c.error }
    }
    if (-not (Test-JsonOk "$live\live-check.json")) { Fail "the live watcher and foliage check (log: $work\ue-live.log)" }
    if (Test-Crash @("$work\ue-live.log")) { Fail 'the live editor run asserted or crashed (log above)' }
}

if ($failed) { Write-Host 'plugin test: FAIL'; exit 1 }
Write-Host 'plugin test: PASS'
