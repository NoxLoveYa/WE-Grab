# Local development only: downloads and verifies the pinned gyan.dev ffmpeg "essentials" build, so `npm run tauri dev`
# has an ffmpeg. Release builds ship a minimal custom ffmpeg built from source in CI instead.
# Idempotent: when the stamp matches AND the installed exe still hashes to the value in it, nothing is downloaded.
# Run with -Force to re-fetch. Works on Windows PowerShell 5.1 and PowerShell 7.
param(
    [switch]$Force,
    # Test hook: overrides the expected zip SHA-256 (e.g. to prove a wrong hash fails). Leave empty normally.
    [string]$Sha256 = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Version = '9.1'
$Sha = 'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd'
if ($Sha256) { $Sha = $Sha256.ToLowerInvariant() }
$Urls = @(
    'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip',
    'https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip'
)

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Bin = Join-Path $Root 'src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe'
$Stamp = Join-Path $Root 'src-tauri\binaries\.ffmpeg-version'
$Probe = Join-Path $Root 'tools\ffprobe.exe'
$Licenses = Join-Path $Root 'src-tauri\licenses'
# The stamp is "<version> <zip sha256> <sha256 of the extracted ffmpeg.exe>". The third part is checked on every run:
# a stamp alone says nothing about a binary that was replaced or truncated afterwards.
$StampPrefix = "$Version $Sha"

function Get-Sha256([string]$Path) { (Get-FileHash -Algorithm SHA256 -Path $Path).Hash.ToLowerInvariant() }

# Release builds (.github/workflows/release.yml) put the minimal CI-built ffmpeg in place themselves, and `npm run tauri`
# runs this script first: with this variable set it only checks that the sidecar is there and leaves it alone.
if ($env:WEGRAB_SKIP_FFMPEG_FETCH -eq '1') {
    if (-not (Test-Path $Bin)) { throw "WEGRAB_SKIP_FFMPEG_FETCH is set but $Bin does not exist." }
    Write-Host 'WEGRAB_SKIP_FFMPEG_FETCH is set: keeping the ffmpeg sidecar as it is.'
    exit 0
}

if (-not $Force -and (Test-Path $Bin) -and (Test-Path $Probe) -and (Test-Path $Stamp)) {
    $parts = @((Get-Content -Raw $Stamp).Trim() -split '\s+')
    if ($parts.Count -eq 3 -and "$($parts[0]) $($parts[1])" -eq $StampPrefix -and $parts[2] -eq (Get-Sha256 $Bin)) {
        Write-Host "ffmpeg $Version present (sha256 verified)"
        exit 0
    }
    Write-Host 'ffmpeg stamp or binary hash does not match: fetching again.'
}

# From here on the install is being replaced: a half-done run must never look like "present".
if (Test-Path $Stamp) { Remove-Item -Force $Stamp }

$installing = $false
$Tmp = Join-Path $env:TEMP ('wegrab-ffmpeg-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    $Zip = Join-Path $Tmp 'ffmpeg.zip'
    $ok = $false
    foreach ($u in $Urls) {
        try {
            Write-Host "Downloading $u"
            Invoke-WebRequest -UseBasicParsing -Uri $u -OutFile $Zip
            $ok = $true
            break
        } catch {
            Write-Host "Download failed: $($_.Exception.Message)"
            if (Test-Path $Zip) { Remove-Item -Force $Zip }
        }
    }
    if (-not $ok) { throw 'Could not download ffmpeg from any source.' }

    $actual = (Get-FileHash -Algorithm SHA256 -Path $Zip).Hash.ToLowerInvariant()
    if ($actual -ne $Sha) {
        Remove-Item -Force $Zip
        throw "SHA-256 mismatch: expected $Sha, got $actual"
    }
    Write-Host "SHA-256 ok ($actual)"

    $Out = Join-Path $Tmp 'x'
    Expand-Archive -Path $Zip -DestinationPath $Out
    $ff = Get-ChildItem -Path $Out -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
    $fp = Get-ChildItem -Path $Out -Recurse -Filter 'ffprobe.exe' | Select-Object -First 1
    if (-not $ff -or -not $fp) { throw 'ffmpeg.exe or ffprobe.exe not found in the archive.' }
    $Dist = Split-Path -Parent $ff.DirectoryName   # the folder that holds bin\, LICENSE, README.txt

    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Bin), (Split-Path -Parent $Probe), $Licenses | Out-Null
    $installing = $true
    Copy-Item -Force $ff.FullName $Bin
    Copy-Item -Force $fp.FullName $Probe
    $lic = Get-ChildItem -Path $Dist -File -Filter 'LICENSE*' | Select-Object -First 1
    $readme = Get-ChildItem -Path $Dist -File -Filter 'README.txt' | Select-Object -First 1
    if ($lic) { Copy-Item -Force $lic.FullName (Join-Path $Licenses 'ffmpeg-LICENSE.txt') }
    if ($readme) { Copy-Item -Force $readme.FullName (Join-Path $Licenses 'ffmpeg-build-README.txt') }

    # Verify the installed binary. Full paths, no cd into the extracted dir.
    $first = (& $Bin -hide_banner -version | Select-Object -First 1)
    if (-not "$first".Contains("ffmpeg version $Version")) { throw "Unexpected ffmpeg version line: $first" }
    $enc = (& $Bin -hide_banner -encoders) -join "`n"
    $need = @('libx264 ', 'libx264rgb', 'libvpx-vp9', 'libwebp ', 'ffv1', ' png ', 'mjpeg', ' gif ')
    $missing = @($need | Where-Object { -not $enc.Contains($_) })
    if ($missing.Count -gt 0) { throw "ffmpeg is missing encoders: $($missing -join ', ')" }

    $exeSha = Get-Sha256 $Bin
    Set-Content -Path $Stamp -Value "$StampPrefix $exeSha" -Encoding ASCII
    Write-Host "ffmpeg.exe sha256: $exeSha"
    $mb = '{0:N1}' -f ((Get-Item $Bin).Length / 1MB)
    Write-Host $first
    Write-Host "ffmpeg.exe: $mb MB"
} catch {
    # Do not leave a half-installed, unverified binary behind (a failure before the copy keeps the old one).
    if ($installing -and (Test-Path $Bin)) { Remove-Item -Force $Bin }
    throw
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
