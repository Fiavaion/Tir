# Render the start-up picker thumbnails (480x300 JPEG per shipped Scene, Recipe and Advanced
# lesson) into scenes\thumbs. Windows twin of scene-thumbs.sh.
#   pwsh scripts/scene-thumbs.ps1              every Scene, Recipe and Advanced lesson
#   pwsh scripts/scene-thumbs.ps1 caldera      just the named slugs
# tir-ui compiles the files in (crates/tir-ui/src/picker.rs), so rebuild the app afterwards.
# TIR_THUMB_QUALITY changes the JPEG quality (default 72).
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
$quality = if ($env:TIR_THUMB_QUALITY) { $env:TIR_THUMB_QUALITY } else { '72' }

cargo build --release -p tir-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& target\release\tir.exe thumbs --out scenes\thumbs --quality $quality @args
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$kb = [math]::Round((Get-ChildItem scenes\thumbs -File | Measure-Object Length -Sum).Sum / 1KB)
"$kb KB in scenes\thumbs"
