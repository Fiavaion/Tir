#Requires -Version 7
# Local CI for Windows, the PowerShell twin of ci.sh: fmt, clippy, deny (if installed), tests.
#
#   pwsh scripts/ci.ps1                 everything, as ci.sh does
#   pwsh scripts/ci.ps1 -SkipSlow       leave out tir-cli's river_guide tests (~18 min in debug)
#   pwsh scripts/ci.ps1 -TestsOnly      tests only (the Windows workflow runs fmt/clippy itself)
#
# Any other arguments go to cargo test, as with ci.sh. PowerShell swallows a bare `--`, so quote
# it to reach the test binaries: pwsh scripts/ci.ps1 water '--' --nocapture
#
# cargo is called directly, never through a PowerShell function: a function would drop the `--`
# that separates cargo's options from clippy's and rustfmt's.
param(
    [switch]$SkipSlow,
    [switch]$TestsOnly
)
$ErrorActionPreference = 'Stop'
$rest = $args
Set-Location (Join-Path $PSScriptRoot '..')

function Assert-Ok([string]$step) {
    if ($LASTEXITCODE -ne 0) { throw "$step failed (exit $LASTEXITCODE)" }
}

if (-not $TestsOnly) {
    cargo fmt --all '--' --check
    Assert-Ok 'cargo fmt'
    cargo clippy --workspace --all-targets '--' -D warnings
    Assert-Ok 'cargo clippy'
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        cargo deny check licenses
        Assert-Ok 'cargo deny'
    } else {
        Write-Host 'cargo-deny not installed; skipping'
    }
}

if ($SkipSlow) {
    # cargo cannot exclude one test target, so run tir-cli's targets by name without river_guide.
    cargo test --workspace --exclude tir-cli @rest
    Assert-Ok 'cargo test (workspace without tir-cli)'
    $tests = Get-ChildItem crates/tir-cli/tests -Filter *.rs |
        Where-Object { $_.BaseName -ne 'river_guide' } |
        ForEach-Object { '--test'; $_.BaseName }
    cargo test -p tir-cli --lib --bins --examples @tests @rest
    Assert-Ok 'cargo test (tir-cli)'
    cargo test -p tir-cli --doc @rest
    Assert-Ok 'cargo test (tir-cli doc tests)'
} else {
    cargo test --workspace @rest
    Assert-Ok 'cargo test'
}
