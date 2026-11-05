# Make an Unreal project to open and look at: a Scene pushed with the starter landscape material, imported into a
# copy of the probe project and saved as a level that opens on start. The PowerShell twin of ue-viewer-project.sh.
# Headless; never opens the GUI editor. A crash fails the run without opening a crash-report dialog.
# Usage: scripts\ue-viewer-project.ps1 [scene.tir]   (default scenes\river-gorge.tir)
# Env: TIR_VIEWER (default Documents\Tir\Unreal\TirViewer, outside the repo), TIR_VIEWER_MAP
# (default /Game/Tir/RiverGorge_Materials). Rebuilds the folder's Content\ and Push\ each time.
param([string]$Scene = '')
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Spike = Join-Path $Root 'docs\spikes\ue-headless'
. (Join-Path $PSScriptRoot 'ue-lib.ps1')
if (-not (Test-Path $script:UePath)) { Write-Host "UE 5.8 not found at $script:UePath"; exit 1 }

if (-not $Scene) { $Scene = Join-Path $Root 'scenes\river-gorge.tir' }
$docs = [Environment]::GetFolderPath('MyDocuments')
$view = if ($env:TIR_VIEWER) { $env:TIR_VIEWER } else { Join-Path $docs 'Tir\Unreal\TirViewer' }
$env:TIR_SAVE_MAP = if ($env:TIR_VIEWER_MAP) { $env:TIR_VIEWER_MAP } else { '/Game/Tir/RiverGorge_Materials' }
# This script rebuilds Content\ and Push\ in $view: only a folder named TirViewer may be emptied.
if ($view -match '\.\.') { Write-Host "refusing TIR_VIEWER=$view (contains ..)"; exit 1 }
$view = [IO.Path]::GetFullPath($view).TrimEnd('\', '/')
if ((Split-Path -Leaf $view) -ne 'TirViewer') { Write-Host "refusing TIR_VIEWER=$view (the folder must be named TirViewer)"; exit 1 }
New-Item -ItemType Directory -Force "$view\Config" | Out-Null
foreach ($d in "$view\Content", "$view\Push") {
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
}
$uproject = (Get-Content -Raw "$Spike\TirProbe.uproject").Replace('"Tir headless import test"', '"Tir viewer: a Scene imported with its landscape material"')
[IO.File]::WriteAllText("$view\TirViewer.uproject", $uproject, [Text.UTF8Encoding]::new($false))
Copy-Item "$Spike\Config\*.ini" "$view\Config\" -Force
$mapName = $env:TIR_SAVE_MAP.Substring($env:TIR_SAVE_MAP.LastIndexOf('/') + 1)
Add-Content "$view\Config\DefaultEngine.ini" @"

[/Script/EngineSettings.GameMapsSettings]
EditorStartupMap=$($env:TIR_SAVE_MAP).$mapName
GameDefaultMap=$($env:TIR_SAVE_MAP).$mapName
"@
$env:TIR_BRIDGE_DIR = "$view\Push"
$env:TIR_BRIDGE = "$view\Push\Tir"
cargo build --release -p tir-cli | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
& (Join-Path $Root 'target\release\tir.exe') push $Scene --starter-material --fit
# Crash lines fail the run. No crash reporter is closed by name here beyond Invoke-Ue's probe filter: TirViewer is
# the owner's own project, and the -ini flag already stops new dialogs.
foreach ($step in 'save', 'check') {
    Invoke-Ue "run_viewer_$step.py" "$view\Push\ue-$step.log" -Project "$view\TirViewer.uproject"
    Select-String -Path "$view\Push\ue-$step.log" -Pattern 'TIRV[WC] (load|import|save|check|done)|\[tir\] (WARNING|STEP FAILED)' |
        ForEach-Object { $l = $_.Line -replace '^.*LogPython: ', ''; $l.Substring(0, [Math]::Min(400, $l.Length)) } |
        Select-Object -Unique | ForEach-Object { Write-Host $_ }
    Select-String -Path "$view\Push\ue-$step.log" -Pattern 'Weight_.* contains no miplevels' | ForEach-Object { $_.Line -replace '^.*LogTexture: ', '' } |
        Select-Object -Unique | ForEach-Object { Write-Host $_ }
    if (Test-Crash @("$view\Push\ue-$step.log")) { Write-Host "FAILED: the $step editor run asserted or crashed (log above)"; exit 1 }
}
$bridge = $env:TIR_BRIDGE
if (-not (Test-Path "$bridge\viewer-save.json") -or -not (Test-Path "$bridge\viewer-check.json")) { Write-Host 'FAILED: viewer-save.json or viewer-check.json was not written'; exit 1 }
$s = Get-Content -Raw "$bridge\viewer-save.json" | ConvertFrom-Json
$c = Get-Content -Raw "$bridge\viewer-check.json" | ConvertFrom-Json
Write-Host "save: ok=$($s.ok) tries=$($s.tries) camera=$($s.camera)"
foreach ($p in $c.checks.PSObject.Properties) { Write-Host ('  {0,-4} {1}' -f $(if ($p.Value) { 'ok' } else { 'FAIL' }), $p.Name) }
Write-Host "  material: $($c.landscape_material) (parent $($c.parent))"
if (-not ($s.ok -eq $true -and $c.ok -eq $true)) { exit 1 }
Write-Host "open: $view\TirViewer.uproject (starts in $($env:TIR_SAVE_MAP))"
