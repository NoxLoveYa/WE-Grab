# Runs every ffmpeg command line WE-Grab uses (the ones in src-tauri/src/ffmpeg.rs) against an ffmpeg.exe, decodes the
# results the way the live tests do, and fails if anything is missing or wrong. CI runs it against the minimal build,
# so a component that was left out of `--enable-...` fails there instead of in the app.
#
#   scripts/smoke-ffmpeg.ps1 -Ffmpeg path\to\ffmpeg.exe
#
# Needs no ffprobe, no desktop and no Wallpaper Engine: the "frames" are a synthetic raw bgr0 gradient. Works on
# Windows PowerShell 5.1 and PowerShell 7.
param(
    [Parameter(Mandatory)][string]$Ffmpeg
)

$ErrorActionPreference = 'Stop'
$Ffmpeg = (Resolve-Path $Ffmpeg).Path
$W = 320; $H = 180; $FPS = 30
$FrameCount = 24   # recorded frames (stage 1)
$K = 4         # loop crossfade frames
$N = 20        # output frames of the looped clips: n + k = recorded

$Work = Join-Path ([System.IO.Path]::GetTempPath()) ('wegrab-smoke-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Work | Out-Null
$failures = New-Object System.Collections.Generic.List[string]

function Quote([string]$a) { if ($a -match '[\s"]' ) { '"' + ($a -replace '"', '\"') + '"' } else { $a } }

# Runs ffmpeg like the app does (stdin frames optional, stdout and stderr drained). Returns exit code and stderr.
function Invoke-Ffmpeg([string[]]$ArgList, [byte[][]]$Stdin = $null) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Ffmpeg
    $psi.Arguments = ($ArgList | ForEach-Object { Quote $_ }) -join ' '
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    try {
        if ($Stdin) { foreach ($f in $Stdin) { $p.StandardInput.BaseStream.Write($f, 0, $f.Length) } }
    } catch { } finally { $p.StandardInput.Close() }
    $p.WaitForExit()
    [pscustomobject]@{ Code = $p.ExitCode; Out = $out.Result; Err = $err.Result.Trim() }
}

function Check([string]$Name, [scriptblock]$Body) {
    try {
        & $Body
        Write-Host "ok    $Name"
    } catch {
        Write-Host "FAIL  $Name : $($_.Exception.Message)" -ForegroundColor Red
        $failures.Add($Name) | Out-Null
    }
}

# --- the same prefix and argument shapes as src-tauri/src/ffmpeg.rs (golden tests there) --------------------------
$Prefix = @('-hide_banner', '-loglevel', 'error', '-nostats', '-progress', 'pipe:1', '-y')
$PostYuv = 'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p'
$Tags = @('-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-color_range', 'tv')

function Run([string[]]$ArgList, $Stdin = $null) {
    $r = Invoke-Ffmpeg $ArgList $Stdin
    if ($r.Code -ne 0) { throw "exit code $($r.Code): $($r.Err)" }
    if ($r.Err) { throw "ffmpeg wrote to stderr: $($r.Err)" }
    $r
}

# The loop graph of ffmpeg.rs::video_graph: input 0 trims k frames off the start, input 1 keeps the first k frames.
function Graph([int]$n, [int]$k, [string]$scale, [string]$post) {
    $join = { param($parts) ($parts | Where-Object { $_ }) -join ',' }
    if ($k -eq 0) {
        $chain = & $join @($scale, $post)
        return "[0:v]$(if ($chain) { $chain } else { 'null' })[v]"
    }
    $fade = ($k / $FPS).ToString('F6', [cultureinfo]::InvariantCulture)
    $off = (($n - $k) / $FPS).ToString('F6', [cultureinfo]::InvariantCulture)
    $a = & $join @("trim=start_frame=$k", 'setpts=PTS-STARTPTS', $scale)
    $b = & $join @("trim=end_frame=$k", 'setpts=PTS-STARTPTS', $scale)
    $x = & $join @("xfade=transition=fade:duration=${fade}:offset=${off}", $post)
    "[0:v]$a[a];[1:v]$b[b];[a][b]$x[v]"
}

# Decodes a file to rgb24 and returns how many frames of $w x $h it holds.
function Count-Frames([string]$Path, [int]$w, [int]$h) {
    $raw = Join-Path $Work 'decoded.raw'
    if (Test-Path $raw) { Remove-Item $raw }
    $r = Invoke-Ffmpeg @('-hide_banner', '-loglevel', 'error', '-nostdin', '-y', '-i', $Path, '-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'rgb24', $raw)
    if ($r.Code -ne 0 -or $r.Err) { throw "decode failed ($($r.Code)): $($r.Err)" }
    $len = (Get-Item $raw).Length
    if ($len % ($w * $h * 3) -ne 0) { throw "decoded $len bytes, not a whole number of ${w}x${h} frames" }
    [int]($len / ($w * $h * 3))
}

try {
    Write-Host "ffmpeg: $Ffmpeg"
    $ver = (Invoke-Ffmpeg @('-hide_banner', '-version')).Out
    Write-Host ($ver -split "`r?`n" | Select-Object -First 2 | Out-String).TrimEnd()

    # ---- what the build contains -------------------------------------------------------------------------------
    function Listing([string]$flag) { (Invoke-Ffmpeg @('-hide_banner', $flag)).Out }
    Check 'GPL build with libx264, libvpx, libwebp' {
        $conf = (Invoke-Ffmpeg @('-hide_banner', '-buildconf')).Out
        foreach ($f in '--enable-gpl', '--enable-version3', '--enable-libx264', '--enable-libvpx', '--enable-libwebp') {
            if (-not $conf.Contains($f)) { throw "buildconf lacks $f" }
        }
    }
    Check 'encoders' {
        $t = Listing '-encoders'
        foreach ($e in 'libx264 ', 'libx264rgb', 'libvpx-vp9', 'libwebp ', 'ffv1', ' png ', 'mjpeg', ' gif ', 'rawvideo') {
            if (-not $t.Contains($e)) { throw "missing encoder $e" }
        }
    }
    Check 'muxers' {
        $t = Listing '-muxers'
        foreach ($e in 'matroska', ' mp4 ', ' webm ', ' gif ', ' image2 ', ' webp ', 'rawvideo') {
            if (-not $t.Contains($e)) { throw "missing muxer $e" }
        }
    }
    Check 'filters' {
        $t = Listing '-filters'
        foreach ($e in ' scale ', ' xfade ', ' trim ', ' setpts ', ' palettegen ', ' paletteuse ', ' format ', ' crop ', ' fps ') {
            if (-not $t.Contains($e)) { throw "missing filter $e" }
        }
    }
    Check 'protocols are only file and pipe' {
        $t = (Listing '-protocols') -split "`r?`n" | Where-Object { $_ -match '^\s+\S+$' } | ForEach-Object { $_.Trim() }
        $extra = @($t | Where-Object { $_ -notin 'file', 'pipe' })
        if ($extra.Count -gt 0) { throw "unexpected protocols: $($extra -join ', ')" }
    }

    # ---- synthetic raw bgr0 frames: a gradient that scrolls, so every frame differs ------------------------------
    $base = New-Object byte[] ($W * $H * 4)
    for ($y = 0; $y -lt $H; $y++) {
        for ($x = 0; $x -lt $W; $x++) {
            $i = ($y * $W + $x) * 4
            $base[$i] = [byte](($x * 255) / $W)          # B
            $base[$i + 1] = [byte](($y * 255) / $H)      # G
            $base[$i + 2] = [byte]((($x + $y) * 255) / ($W + $H))   # R
            $base[$i + 3] = 0
        }
    }
    $frames = New-Object 'byte[][]' $FrameCount
    for ($f = 0; $f -lt $FrameCount; $f++) {
        $b = New-Object byte[] $base.Length
        $shift = ($f * 16 * 4) % $base.Length
        [Array]::Copy($base, $shift, $b, 0, $base.Length - $shift)
        [Array]::Copy($base, 0, $b, $base.Length - $shift, $shift)
        $frames[$f] = $b
    }
    $size = "${W}x${H}"
    $rawIn = @('-f', 'rawvideo', '-pix_fmt', 'bgr0', '-video_size', $size)

    # ---- stills: one raw frame on stdin ------------------------------------------------------------------------
    $stills = @(
        @{ Name = 'still png'; Out = 'still.png'; W = $W; H = $H
           Args = @('-c:v', 'png', '-pred', 'mixed', '-pix_fmt', 'rgb24', '-update', '1', '-f', 'image2') },
        @{ Name = 'still png scaled'; Out = 'still-scaled.png'; W = 160; H = 90; Scale = 'scale=160:90:flags=lanczos'
           Args = @('-c:v', 'png', '-pred', 'mixed', '-pix_fmt', 'rgb24', '-update', '1', '-f', 'image2') },
        @{ Name = 'still jpg'; Out = 'still.jpg'; W = $W; H = $H
           Args = @('-c:v', 'mjpeg', '-q:v', '4', '-pix_fmt', 'yuvj444p', '-update', '1', '-f', 'image2') },
        @{ Name = 'still webp lossy'; Out = 'still.webp'; W = $W; H = $H
           Args = @('-c:v', 'libwebp', '-lossless', '0', '-quality', '90', '-compression_level', '6', '-preset', 'picture', '-pix_fmt', 'yuv420p', '-f', 'webp') },
        @{ Name = 'still webp lossless'; Out = 'still-lossless.webp'; W = $W; H = $H
           Args = @('-c:v', 'libwebp', '-lossless', '1', '-quality', '100', '-compression_level', '6', '-pix_fmt', 'bgra', '-f', 'webp') }
    )
    foreach ($s in $stills) {
        Check $s.Name {
            $out = Join-Path $Work $s.Out
            $a = $Prefix + $rawIn + @('-i', 'pipe:0', '-frames:v', '1')
            if ($s.Scale) { $a += @('-vf', $s.Scale) }
            $a += $s.Args + @($out)
            [void](Run $a @(, $frames[0]))
            $n = Count-Frames $out $s.W $s.H
            if ($n -ne 1) { throw "decoded $n frames, expected 1" }
        }
    }

    # ---- clip stage 1: raw frames on stdin -> lossless temp MKV --------------------------------------------------
    $capture = Join-Path $Work 'capture.mkv'
    Check 'stage 1: libx264rgb lossless matroska' {
        $a = $Prefix + $rawIn + @('-framerate', "$FPS", '-i', 'pipe:0', '-c:v', 'libx264rgb', '-preset', 'ultrafast', '-qp', '0', '-g', "$FPS", '-pix_fmt', 'bgr0', '-f', 'matroska', $capture)
        [void](Run $a $frames)
        $n = Count-Frames $capture $W $H
        if ($n -ne $FrameCount) { throw "decoded $n frames, expected $FrameCount" }
    }

    # ---- clip stage 2: one or two passes per format, without and with the loop crossfade -------------------------
    foreach ($case in @(@{ K = 0; N = $FrameCount; Tag = 'plain' }, @{ K = $K; N = $N; Tag = 'loop' })) {
        $k = $case.K; $n = $case.N; $tag = $case.Tag
        $head = $Prefix + @('-nostdin', '-i', $capture)
        if ($k -gt 0) { $head += @('-i', $capture) }
        $inputs = if ($k -gt 0) { 2 } else { 1 }

        Check "stage 2 mp4 libx264 ($tag)" {
            $out = Join-Path $Work "clip-$tag.mp4"
            $a = $head + @('-filter_complex', (Graph $n $k '' $PostYuv), '-map', '[v]', '-an', '-c:v', 'libx264', '-preset', 'slow', '-crf', '18', '-profile:v', 'high', '-pix_fmt', 'yuv420p') + $Tags + @('-movflags', '+faststart', '-f', 'mp4', $out)
            [void](Run $a)
            $c = Count-Frames $out $W $H
            if ($c -ne $n) { throw "decoded $c frames, expected $n" }
        }
        Check "stage 2 webm libvpx-vp9 ($tag)" {
            $out = Join-Path $Work "clip-$tag.webm"
            $a = $head + @('-filter_complex', (Graph $n $k '' $PostYuv), '-map', '[v]', '-an', '-c:v', 'libvpx-vp9', '-crf', '28', '-b:v', '0', '-deadline', 'good', '-cpu-used', '4', '-row-mt', '1', '-tile-columns', '2', '-auto-alt-ref', '1', '-lag-in-frames', '25', '-pix_fmt', 'yuv420p') + $Tags + @('-f', 'webm', $out)
            [void](Run $a)
            $c = Count-Frames $out $W $H
            if ($c -ne $n) { throw "decoded $c frames, expected $n" }
        }
        Check "stage 2 mkv ffv1 ($tag)" {
            $out = Join-Path $Work "clip-$tag.mkv"
            $a = $head + @('-filter_complex', (Graph $n $k '' 'format=bgr0'), '-map', '[v]', '-an', '-c:v', 'ffv1', '-level', '3', '-coder', '1', '-context', '1', '-g', '1', '-slices', '16', '-slicecrc', '1', '-pix_fmt', 'bgr0', '-f', 'matroska', $out)
            [void](Run $a)
            $c = Count-Frames $out $W $H
            if ($c -ne $n) { throw "decoded $c frames, expected $n" }
        }
        foreach ($dither in 'sierra2_4a', 'bayer:bayer_scale=3', 'none') {
            Check "stage 2 gif palettegen + paletteuse $dither ($tag)" {
                $pal = Join-Path $Work 'palette.png'
                $out = Join-Path $Work "clip-$tag.gif"
                $scale = 'scale=160:90:flags=lanczos'
                $a1 = $head + @('-filter_complex', ((Graph $n $k $scale '') + ';[v]palettegen=max_colors=128:stats_mode=diff[p]'), '-map', '[p]', '-frames:v', '1', '-update', '1', '-f', 'image2', $pal)
                [void](Run $a1)
                $a2 = $head + @('-i', $pal, '-filter_complex', ((Graph $n $k $scale '') + ";[v][${inputs}:v]paletteuse=dither=${dither}:diff_mode=rectangle[o]"), '-map', '[o]', '-loop', '0', '-f', 'gif', $out)
                [void](Run $a2)
                $c = Count-Frames $out 160 90
                if ($c -ne $n) { throw "decoded $c frames, expected $n" }
            }
        }
    }
} finally {
    Remove-Item -Recurse -Force $Work -ErrorAction SilentlyContinue
}

if ($failures.Count -gt 0) {
    Write-Host "`n$($failures.Count) check(s) failed: $($failures -join '; ')" -ForegroundColor Red
    exit 1
}
Write-Host "`nAll smoke checks passed." -ForegroundColor Green
exit 0
