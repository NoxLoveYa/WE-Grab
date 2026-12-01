# Checks the files of a release before they are published: the portable zip and the NSIS installer must each hold we-grab.exe,
# the minimal ffmpeg.exe (compared by SHA-256 with the one CI built), LICENSE, NOTICE and the license text of every
# library inside ffmpeg. Exit code 0 only when everything is there.
#
#   scripts/check-release.ps1 -Portable <zip> -Installer <setup.exe> -FfmpegSha256 <hex> [-Sources <tar.xz>]
#
# The installer is unpacked with 7-Zip (7z on PATH, preinstalled on GitHub's Windows runners); without it only the
# zip is checked, unless -RequireInstaller is given. Works on Windows PowerShell 5.1 and PowerShell 7.
param(
    [Parameter(Mandatory)][string]$Portable,
    [string]$Installer = '',
    [Parameter(Mandatory)][string]$FfmpegSha256,
    [string]$Sources = '',
    [switch]$RequireInstaller
)

$ErrorActionPreference = 'Stop'
$FfmpegSha256 = $FfmpegSha256.Trim().ToLowerInvariant()
$problems = New-Object System.Collections.Generic.List[string]
function Fail([string]$m) { Write-Host "FAIL  $m" -ForegroundColor Red; $problems.Add($m) | Out-Null }
function Pass([string]$m) { Write-Host "ok    $m" }
function Get-Sha256([string]$Path) { (Get-FileHash -Algorithm SHA256 -Path $Path).Hash.ToLowerInvariant() }

$required = @(
    'we-grab.exe', 'ffmpeg.exe', 'LICENSE',
    'licenses/NOTICE.txt', 'licenses/ffmpeg-LICENSE.txt', 'licenses/x264-COPYING.txt',
    'licenses/libvpx-LICENSE.txt', 'licenses/libvpx-PATENTS.txt',
    'licenses/libwebp-COPYING.txt', 'licenses/libwebp-PATENTS.txt', 'licenses/zlib-LICENSE.txt'
)

function Check-Folder([string]$What, [string]$Dir, [string[]]$Extra) {
    $root = (Get-Item -LiteralPath $Dir).FullName.TrimEnd('\')
    $files = @(Get-ChildItem -LiteralPath $root -Recurse -File | ForEach-Object { $_.FullName.Substring($root.Length + 1) -replace '\\', '/' })
    foreach ($r in $required + $Extra) {
        if ($files -contains $r) { Pass "$What has $r" } else { Fail "$What is missing $r" }
    }
    $ff = Join-Path $root 'ffmpeg.exe'
    if (Test-Path $ff) {
        $h = Get-Sha256 $ff
        if ($h -eq $FfmpegSha256) { Pass "$What ffmpeg.exe is the CI build ($h)" } else { Fail "$What ffmpeg.exe is $h, expected $FfmpegSha256" }
    }
    foreach ($f in 'licenses/NOTICE.txt', 'licenses/ffmpeg-LICENSE.txt', 'LICENSE') {
        $p = Join-Path $root $f
        if ((Test-Path $p) -and ((Get-Item $p).Length -lt 500)) { Fail "$What $f looks empty" }
    }
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('wegrab-check-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    # ---- portable zip ---------------------------------------------------------------------------------------------
    $zipDir = Join-Path $tmp 'zip'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $names = [System.IO.Compression.ZipFile]::OpenRead((Resolve-Path $Portable).Path)
    try {
        $bad = @($names.Entries | Where-Object { $_.FullName.Contains('\') })
        if ($bad.Count -gt 0) { Fail "zip entries use backslashes: $($bad[0].FullName)" } else { Pass 'zip entries use / separators' }
    } finally { $names.Dispose() }
    Expand-Archive -Path $Portable -DestinationPath $zipDir
    Check-Folder 'portable zip' $zipDir @('portable', 'README.txt')
    if ((Get-Item (Join-Path $zipDir 'portable')).Length -ne 0) { Fail 'portable marker is not empty' }

    # ---- installer --------------------------------------------------------------------------------------------------
    if ($Installer) {
        $sevenZip = Get-Command 7z -ErrorAction SilentlyContinue
        if (-not $sevenZip) { $c = 'C:\Program Files\7-Zip\7z.exe'; if (Test-Path $c) { $sevenZip = Get-Item $c } }
        if ($sevenZip) {
            $exe = if ($sevenZip -is [System.Management.Automation.ApplicationInfo]) { $sevenZip.Source } else { $sevenZip.FullName }
            $instDir = Join-Path $tmp 'installer'
            & $exe x -y "-o$instDir" (Resolve-Path $Installer).Path | Out-Null
            if ($LASTEXITCODE -ne 0) { Fail "7z could not unpack the installer (exit code $LASTEXITCODE)" }
            else { Check-Folder 'installer' $instDir @() }
        } elseif ($RequireInstaller) {
            Fail '7z not found: cannot look inside the installer'
        } else {
            Write-Warning '7z not found: the installer was not unpacked.'
        }
    }

    # ---- sources tarball ----------------------------------------------------------------------------------------------
    if ($Sources) {
        $list = @(& tar -tf (Resolve-Path $Sources).Path)
        foreach ($needle in 'BUILD-INFO.txt', 'build-scripts/build.sh', 'sources/ffmpeg-', 'sources/x264-', 'sources/libvpx-', 'sources/libwebp-', 'sources/zlib-', 'licenses/x264-COPYING.txt') {
            if (@($list | Where-Object { $_ -like "*$needle*" }).Count -gt 0) { Pass "sources tarball has $needle" } else { Fail "sources tarball is missing $needle" }
        }
    }
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

if ($problems.Count -gt 0) {
    Write-Host "`n$($problems.Count) problem(s)." -ForegroundColor Red
    exit 1
}
Write-Host "`nRelease files look right." -ForegroundColor Green
exit 0
