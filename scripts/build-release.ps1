# Builds the release exe and installer, then proves the exe leaks neither the build machine's user name nor the repo
# path. rustc embeds absolute source paths (panic locations, debug strings) unless they are remapped, and those paths
# contain C:\Users\<name>\.cargo\... and the checkout folder. CI builds should do the same remapping; this script is for
# local release builds.
#
#   scripts/build-release.ps1              # exe + NSIS installer
#   scripts/build-release.ps1 -NoBundle    # exe only (faster; enough for package-portable.ps1)
#
# Works on Windows PowerShell 5.1 and PowerShell 7. Exit code 0 only when the build succeeded AND the check is clean.
param([switch]$NoBundle)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$RustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }

# rustc applies the LAST matching --remap-path-prefix, so the broad one goes first.
$remap = @(
    "--remap-path-prefix=$($env:USERPROFILE)=/home",
    "--remap-path-prefix=$CargoHome=/cargo",
    "--remap-path-prefix=$RustupHome=/rustup",
    "--remap-path-prefix=$Root=/src"
)

# CARGO_ENCODED_RUSTFLAGS separates flags with 0x1f, so paths with spaces survive (RUSTFLAGS splits on spaces).
# It overrides RUSTFLAGS, so any flags the caller already set are carried over.
$existing = @()
if ($env:CARGO_ENCODED_RUSTFLAGS) { $existing = @($env:CARGO_ENCODED_RUSTFLAGS -split [char]0x1f) }
elseif ($env:RUSTFLAGS) { $existing = @($env:RUSTFLAGS -split '\s+' | Where-Object { $_ }) }
$savedEncoded = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = (($existing + $remap) -join [char]0x1f)

Push-Location $Root
try {
    $tauriArgs = @('run', 'tauri', 'build')
    if ($NoBundle) { $tauriArgs += @('--', '--no-bundle') }
    Write-Host "npm $($tauriArgs -join ' ')"
    & npm @tauriArgs
    if ($LASTEXITCODE -ne 0) { throw "tauri build failed (exit code $LASTEXITCODE)" }
} finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS = $savedEncoded
}

# ---- leak check ----------------------------------------------------------------------------------------------
$Exe = Join-Path $Root 'src-tauri\target\release\we-grab.exe'
if (-not (Test-Path $Exe)) { throw "$Exe was not produced" }

# Compare as Latin-1 text so every byte maps to one char: an ASCII needle is its own bytes, a UTF-16LE needle is its
# chars interleaved with NULs. Windows strings in the binary can be either.
$latin1 = [System.Text.Encoding]::GetEncoding(28591)
$haystack = $latin1.GetString([System.IO.File]::ReadAllBytes($Exe))
function Test-Leak([string]$needle) {
    $wide = ($needle.ToCharArray() | ForEach-Object { "$_" + [char]0 }) -join ''
    foreach ($n in @($needle, $wide)) {
        if ($haystack.IndexOf($n, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { return $true }
    }
    return $false
}

$needles = @($Root, ($Root -replace '\\', '/'), $env:USERPROFILE)
if ($env:USERNAME.Length -ge 3) { $needles += $env:USERNAME } else { Write-Warning 'USERNAME is too short to search for reliably; skipped.' }

$leaks = @($needles | Select-Object -Unique | Where-Object { Test-Leak $_ })

# The same check the audit used, as a cross-check of the byte search above.
$ss = @(Select-String -Path $Exe -Pattern ([regex]::Escape($env:USERNAME)), ([regex]::Escape($Root)) -List)
if ($ss.Count -gt 0 -and $leaks.Count -eq 0) { $leaks = @('(Select-String match)') }

if ($leaks.Count -gt 0) {
    Write-Host "LEAK: $Exe contains: $($leaks -join ', ')" -ForegroundColor Red
    exit 1
}
$mb = '{0:N1}' -f ((Get-Item $Exe).Length / 1MB)
Write-Host "OK: we-grab.exe ($mb MB) contains neither '$($env:USERNAME)' nor '$Root'." -ForegroundColor Green
exit 0
