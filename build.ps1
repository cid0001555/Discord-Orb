param(
    [switch]$Release
)

$ErrorActionPreference = "Stop"

Write-Host "Building quest_stub (release, size-optimized)..."
cargo build --release -p quest-stub
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ($Release) {
    Write-Host "Building questrunner (release)..."
    cargo build --release -p quest-runner
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $outDir = "target\release"
} else {
    Write-Host "Building questrunner (debug)..."
    cargo build -p quest-runner
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $outDir = "target\debug"
    Copy-Item -Force "target\release\quest_stub.exe" (Join-Path $outDir "quest_stub.exe")
}

Write-Host ""
Write-Host "Build complete:"
Write-Host "  GUI:  $(Join-Path $outDir 'questrunner.exe')"
Write-Host "  Stub: $(Join-Path $outDir 'quest_stub.exe')"
