# Builds WE-Grab_<version>_x64-portable.zip from a finished release build (scripts/build-release.ps1 or
# `npm run tauri build`). The zip holds we-grab.exe, ffmpeg.exe, licenses\, LICENSE, an empty `portable` marker (which
# makes the app keep its settings and WebView2 data in .\data) and a short README.txt.
#
#   scripts/package-portable.ps1 [-OutDir <folder>]
#
# The version comes from src-tauri\tauri.conf.json. Works on Windows PowerShell 5.1 and PowerShell 7.
param(
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Release = Join-Path $Root 'src-tauri\target\release'
if (-not $OutDir) { $OutDir = Join-Path $Release 'bundle\portable' }

$version = (Get-Content -Raw (Join-Path $Root 'src-tauri\tauri.conf.json') | ConvertFrom-Json).version
if (-not $version) { throw 'No version in src-tauri\tauri.conf.json' }

# Everything must already be in the release folder: tauri copies ffmpeg.exe, licenses\ and LICENSE there.
$exe = Join-Path $Release 'we-grab.exe'
$ffmpeg = Join-Path $Release 'ffmpeg.exe'
$licenses = Join-Path $Release 'licenses'
$license = Join-Path $Release 'LICENSE'
if (-not (Test-Path $license)) { $license = Join-Path $Root 'LICENSE' }
foreach ($p in @($exe, $ffmpeg, $licenses, $license)) {
    if (-not (Test-Path $p)) { throw "Missing $p. Run scripts/build-release.ps1 first." }
}

$readme = @"
WE-Grab $version (portable)

WE-Grab captures Wallpaper Engine's live wallpaper as a still or a clip, at each monitor's native resolution.
Run we-grab.exe. Nothing is installed: delete this folder to remove it.

Settings and the app's web view data live in the "data" folder next to we-grab.exe, so the whole folder can be
moved or copied (for example to a USB stick). If that folder isn't writable, WE-Grab uses %APPDATA% instead and
says so. Finished captures go to the folder you pick in the app (Videos\WE-Grab by default); clips use %TEMP%\we-grab
while they are being recorded.

Needs Windows 11 24H2 or newer (x64) and Wallpaper Engine (Steam).
On Windows 10 the WebView2 Runtime must be installed; Windows 11 already has it:
https://developer.microsoft.com/microsoft-edge/webview2/

SmartScreen: this build is not code-signed, so Windows may say "Windows protected your PC - unknown publisher".
Choose "More info" > "Run anyway" if you trust where you got it.

An installed copy and a portable copy share one single-instance lock: while one is running, starting the other
just brings the running window to the front.

WE-Grab is free software under the GNU GPL v3 or later (see LICENSE). It bundles FFmpeg (GPL-3.0); the exact source
of that build is attached to each GitHub release. More notices are in the licenses folder.
"@ -replace "`r?`n", "`r`n"

$name = "WE-Grab_${version}_x64-portable"
$stage = Join-Path $env:TEMP ("wegrab-portable-" + [guid]::NewGuid().ToString('N'))
$content = Join-Path $stage $name
New-Item -ItemType Directory -Path $content | Out-Null
try {
    Copy-Item -Force $exe (Join-Path $content 'we-grab.exe')
    Copy-Item -Force $ffmpeg (Join-Path $content 'ffmpeg.exe')
    Copy-Item -Recurse -Force $licenses (Join-Path $content 'licenses')
    Copy-Item -Force $license (Join-Path $content 'LICENSE')
    New-Item -ItemType File -Path (Join-Path $content 'portable') | Out-Null   # the marker: empty on purpose
    Set-Content -Path (Join-Path $content 'README.txt') -Value $readme -Encoding UTF8

    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $zip = Join-Path $OutDir "$name.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    # Zip the files themselves (not the staging folder), so the archive root holds we-grab.exe directly.
    # Entries are added one by one with `/` in their names: Windows PowerShell 5.1's Compress-Archive and
    # ZipFile.CreateFromDirectory both write `\`, which other unzip tools don't understand.
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $stream = [System.IO.File]::Open($zip, [System.IO.FileMode]::Create)
    try {
        $archive = New-Object System.IO.Compression.ZipArchive($stream, [System.IO.Compression.ZipArchiveMode]::Create)
        try {
            # Get-Item expands a short 8.3 %TEMP% to the long path that Get-ChildItem reports, so the offsets match.
            $base = (Get-Item -LiteralPath $content).FullName.TrimEnd('\')
            Get-ChildItem -LiteralPath $base -Recurse -File | ForEach-Object {
                $entry = $_.FullName.Substring($base.Length + 1) -replace '\\', '/'
                [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $_.FullName, $entry, [System.IO.Compression.CompressionLevel]::Optimal)
            }
        } finally { $archive.Dispose() }
    } finally { $stream.Dispose() }
    $mb = '{0:N1}' -f ((Get-Item $zip).Length / 1MB)
    Write-Host "Created $zip ($mb MB)"
} finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
