# Headless check of the Tir Bridge editor plugin (unreal/TirBridge). Needs UE 5.8 (D:\Program Files\Epic Games\UE_5.8,
# or TIR_UE_EXE) and Visual Studio's C++ tools. Probe project only, and only a copy of it: nothing in docs/ changes.
# 1. Build the plugin with RunUAT BuildPlugin into ue-test\plugin\TirBridgePkg (log: build.log). Warnings from the
#    plugin's own sources are listed and fail the run.
# 2. Copy the probe project (without Content, Saved, Intermediate, DerivedDataCache) to ue-test\plugin\TirProbe and
#    put the built plugin in its Plugins folder.
# 3. `tir push` Rolling Hills with --fit into a scratch bridge folder (TIR_HOME and TIR_BRIDGE_DIR both point into
#    ue-test\plugin, never Documents\Tir), and `tir pull`.
# 4. Run the editor on the copy with run_plugin.py (-TirBridgeNoWatch: the script drives the plugin's steps itself).
#    It imports the push through the plugin, checks the paint layers against the weightmaps, the ground heights
#    before and after, the patch actor, the size tags and a pull, and saves the level under /Game/TirScratch.
# 5. `tir pull-show` must decode the plugin's pull at the project's real size with some relief.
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

if ($failed) { Write-Host 'plugin test: FAIL'; exit 1 }
Write-Host 'plugin test: PASS'
