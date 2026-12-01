# Runs every check in order and stops at the first failure. Exit code 0 means all passed.
# The live tests need a desktop session with Wallpaper Engine running; they only read the screen.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..'
Push-Location $root

function Step([string]$name, [scriptblock]$run) {
    Write-Host "`n=== $name" -ForegroundColor Cyan
    & $run
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: $name (exit code $LASTEXITCODE)" -ForegroundColor Red
        Pop-Location
        exit 1
    }
}

try {
    Step 'fetch ffmpeg'       { npm run fetch-ffmpeg }
    Step 'type check + build' { npm run build }
    Step 'unit tests'         { cargo test --manifest-path src-tauri/Cargo.toml }
    Step 'live tests'         { cargo test --manifest-path src-tauri/Cargo.toml --test live -- --ignored --test-threads=1 --nocapture }
    Step 'clippy'             { cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings }
} catch {
    Write-Host "FAILED: $_" -ForegroundColor Red
    Pop-Location
    exit 1
}

Pop-Location
Write-Host "`nAll checks passed." -ForegroundColor Green
exit 0
