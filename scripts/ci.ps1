#Requires -Version 7
# Local CI for Windows, the PowerShell twin of ci.sh: fmt, clippy, deny (if installed), tests.
#
#   pwsh scripts/ci.ps1                 everything, as ci.sh does
#   pwsh scripts/ci.ps1 -SkipSlow       leave out tir-cli's river_guide tests (~18 min in debug)
#   pwsh scripts/ci.ps1 -TestsOnly      tests only (the Windows workflow runs fmt/clippy itself)
#   pwsh scripts/ci.ps1 -HostedRunner   as -SkipSlow, and of tir-cli's integration tests only cli.rs:
#                                       its whole-Scene suites take a GitHub runner past an hour and
#                                       its memory (27 Nov); they run in the gate on a developer PC
#   pwsh scripts/ci.ps1 -RequireGpu     a GPU test that finds no graphics card fails instead of
#                                       skipping (sets TIR_REQUIRE_GPU); for a developer machine
#
# Any other arguments go to cargo test, as with ci.sh. PowerShell swallows a bare `--`, so quote
# it to reach the test binaries: pwsh scripts/ci.ps1 water '--' --nocapture
#
# cargo is called directly, never through a PowerShell function: a function would drop the `--`
# that separates cargo's options from clippy's and rustfmt's.
param(
    [switch]$SkipSlow,
    [switch]$TestsOnly,
    [switch]$RequireGpu,
    [switch]$HostedRunner
)
$ErrorActionPreference = 'Stop'
$rest = $args
Set-Location (Join-Path $PSScriptRoot '..')

function Assert-Ok([string]$step) {
    if ($LASTEXITCODE -ne 0) { throw "$step failed (exit $LASTEXITCODE)" }
}

if ($RequireGpu) { $env:TIR_REQUIRE_GPU = '1' }
if ($HostedRunner) { $SkipSlow = $true }
# What was left out goes on the last line with the totals, where a gate record is read from.
$notes = @()
if ($HostedRunner) { $notes += "tir-cli's whole-Scene suites left out" }
elseif ($SkipSlow) { $notes += 'river_guide left out' }
if ($TestsOnly) { $notes += 'fmt, clippy and cargo-deny left out' }
if (-not $env:TIR_REQUIRE_GPU) { $notes += 'GPU tests skip without a graphics card' }

if (-not $TestsOnly) {
    cargo fmt --all '--' --check
    Assert-Ok 'cargo fmt'
    cargo clippy --workspace --all-targets '--' -D warnings
    Assert-Ok 'cargo clippy'
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        cargo deny check advisories licenses bans sources
        Assert-Ok 'cargo deny'
    } else {
        Write-Host 'cargo-deny not installed; skipping'
        $notes += 'cargo-deny NOT RUN (not installed)'
    }
}

# Test results go to stdout and build progress to stderr; summing stdout alone gives a reliable
# total at the end.
$results = New-TemporaryFile

if ($SkipSlow) {
    # cargo cannot exclude one test target, so run tir-cli's targets by name without river_guide.
    cargo test --workspace --exclude tir-cli @rest | Tee-Object -FilePath $results -Append
    Assert-Ok 'cargo test (workspace without tir-cli)'
    $tests = Get-ChildItem crates/tir-cli/tests -Filter *.rs |
        Where-Object { $_.BaseName -ne 'river_guide' -and (-not $HostedRunner -or $_.BaseName -eq 'cli') } |
        ForEach-Object { '--test'; $_.BaseName }
    cargo test -p tir-cli --lib --bins --examples @tests @rest | Tee-Object -FilePath $results -Append
    Assert-Ok 'cargo test (tir-cli)'
    cargo test -p tir-cli --doc @rest | Tee-Object -FilePath $results -Append
    Assert-Ok 'cargo test (tir-cli doc tests)'
} else {
    cargo test --workspace @rest | Tee-Object -FilePath $results -Append
    Assert-Ok 'cargo test'
}

$p = 0; $f = 0; $i = 0; $n = 0
foreach ($m in Select-String -Path $results -Pattern '^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored') {
    $g = $m.Matches[0].Groups
    $p += [int]$g[1].Value; $f += [int]$g[2].Value; $i += [int]$g[3].Value; $n++
}
Remove-Item $results
$left = if ($notes) { '; ' + ($notes -join '; ') } else { '' }
Write-Host "ci: $p passed, $f failed, $i ignored ($n test runs)$left"
