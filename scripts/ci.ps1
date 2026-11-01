# Local CI for Windows, the PowerShell twin of ci.sh: fmt, clippy, deny (if installed), tests.
#
#   pwsh scripts/ci.ps1                 everything, as ci.sh does
#   pwsh scripts/ci.ps1 -SkipSlow       leave out tir-cli's river_guide tests (~18 min in debug)
#   pwsh scripts/ci.ps1 -TestsOnly      tests only (the Windows workflow runs fmt/clippy itself)
#
# Any other arguments go to cargo test, as with ci.sh.
param(
    [switch]$SkipSlow,
    [switch]$TestsOnly
)
$ErrorActionPreference = 'Stop'
$rest = $args
Set-Location (Join-Path $PSScriptRoot '..')

function Invoke-Cargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $($args -join ' ') failed (exit $LASTEXITCODE)" }
}

if (-not $TestsOnly) {
    Invoke-Cargo fmt --all -- --check
    Invoke-Cargo clippy --workspace --all-targets -- -D warnings
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        Invoke-Cargo deny check licenses
    } else {
        Write-Host 'cargo-deny not installed; skipping'
    }
}

if ($SkipSlow) {
    # cargo cannot exclude one test target, so run tir-cli's targets by name without river_guide.
    Invoke-Cargo test --workspace --exclude tir-cli @rest
    $tests = Get-ChildItem crates/tir-cli/tests -Filter *.rs |
        Where-Object { $_.BaseName -ne 'river_guide' } |
        ForEach-Object { '--test'; $_.BaseName }
    Invoke-Cargo test -p tir-cli --lib --bins --examples @tests @rest
    Invoke-Cargo test -p tir-cli --doc @rest
} else {
    Invoke-Cargo test --workspace @rest
}
