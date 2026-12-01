# WE-Grab

WE-Grab is a small Windows app that captures [Wallpaper Engine](https://www.wallpaperengine.io/)'s live, fully
rendered wallpaper (all effects) at each monitor's native resolution, without touching your screen. It saves a still
(PNG, JPG, WebP) or a clip (MP4, WebM, GIF, lossless MKV), with an optional seamless loop and an option to crop out
desktop icons.

<!-- Screenshot placeholder: docs/screenshot.png (add once the owner picks a showcase wallpaper) -->

## How it works

- WE-Grab opens one Windows.Graphics.Capture session on the desktop window (**Progman**). That window holds the
  wallpaper Windows composes for every monitor, so nothing has to be minimized, moved or focused.
- It never sends input and never changes a Wallpaper Engine setting. The cursor and the capture border are turned off.
- Each monitor is cropped on the GPU, so a capture is exactly that monitor's native pixels.
- Clips are recorded losslessly in real time, then encoded to the chosen format in a second pass (that is where the
  loop crossfade, the scaling and the GIF palette happen).
- Needs **Windows 11 24H2 or newer**: older builds host the wallpaper in a different window tree.

## Requirements

- Windows 11 24H2 or newer (x64) and Wallpaper Engine (Steam).
- To develop: Rust 1.85 or newer, Node 22 and the WebView2 runtime.

## Develop

```
npm install
npm run tauri dev
```

`npm run tauri dev` runs `scripts/fetch-ffmpeg.ps1` first, which downloads and verifies the pinned ffmpeg 9.1 on the
first run (it is git-ignored). `npm run fetch-ffmpeg -- -Force` re-fetches it.

## Build

```
npm run tauri build
```

The installer lands in `src-tauri/target/release/bundle/nsis/`. It installs `we-grab.exe`, `ffmpeg.exe` and a
`licenses/` folder side by side.

## Test

```
cd src-tauri
cargo test                                                    # unit tests
cargo test --test live -- --ignored --test-threads=1 --nocapture   # live tests: need a desktop session and WE
cd ..
scripts/verify.ps1                                            # everything: fetch, build, tests, live tests, clippy
```

The live tests only read the screen: they press no keys and move no windows. Environment variables:

| Variable | Effect |
|---|---|
| `WEGRAB_FFMPEG` | Use this ffmpeg instead of the bundled one. A path that doesn't exist shows the "ffmpeg is missing" banner. |
| `WEGRAB_EXPECT_ANIMATION` | Set to `1` so the live tests assert the wallpaper moves (distinct frames, loop seam PSNR). |

## Formats

| Format | Encoder | Control (default) |
|---|---|---|
| PNG | lossless | none |
| JPG | MJPEG, full-range 4:4:4 | Quality 50-100 (92) |
| WebP | libwebp | Quality 50-100 (90); "Lossless" switch (off) |
| MP4 (H.264) | libx264, yuv420p, BT.709 | CRF 12-30 (18) |
| WebM (VP9) | libvpx-vp9, yuv420p, BT.709 | CRF 15-50 (28) |
| GIF | two-pass palette | Colors 32-256 (256); dither Smooth / Pattern / None; fps 10, 20, 25 or 50 (20) |
| MKV (lossless FFV1) | FFV1 level 3, intra-only, RGB | none |

Clip options: duration 1-60 s, fps 24 / 30 / 60 (GIF: 10 / 20 / 25 / 50), size Native / 1080p / 720p / custom width
(never upscaled), seamless loop with a crossfade of 0.2-3 s, and "Crop out desktop icons". File names look like
`<wallpaper-title>_M<n>_<yyyymmdd-hhmmss>.<ext>`.

## Tips

- **Wallpaper Engine pause settings.** If WE pauses when another app is focused, maximized or fullscreen, the
  wallpaper freezes while you record. WE-Grab shows a banner when it sees such a setting and a warning after a clip
  that never changed.
- **Disk.** A clip is first recorded losslessly to `%TEMP%\we-grab`: about 0.6 GB for 11 s of 1440p30. WE-Grab checks
  the free space before and while it records.
- **4K at 60 fps** needs about 2 GB/s through the pipe to ffmpeg and may not keep up. WE-Grab repeats frames rather
  than failing and warns when more than 2 % were repeated. Try 30 fps.
- **GIFs get big.** Expect tens of MB for a few seconds at 1440p. 720p is recommended.
- **Desktop icons** are part of the captured desktop. The icon crop removes them by keeping the largest icon-free
  area at the monitor's shape, so the output is smaller than native.

## Licenses

- **WE-Grab's own license is not chosen yet.** (Open decision for the owner; MIT is suggested and is compatible with
  bundling GPL ffmpeg as a separate program.)
- **FFmpeg.** This app bundles FFmpeg 9.1 (https://ffmpeg.org), built by Gyan Doshi
  (https://www.gyan.dev/ffmpeg/builds/), licensed under **GPLv3**. It includes x264, libvpx and libwebp.
  Source: https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz; build configuration:
  `licenses/ffmpeg-build-README.txt`. WE-Grab runs ffmpeg as a separate program over pipes and does not link it. The
  GPLv3 text is in `licenses/ffmpeg-LICENSE.txt`, and the About dialog has an "Open license files" button.

### Release checklist

- [ ] Attach `ffmpeg-9.1.tar.xz` and gyan's build `README.txt` (the same file as `licenses/ffmpeg-build-README.txt`)
      to every published release, to provide the Corresponding Source under GPLv3 section 6.
- [ ] Pick and add WE-Grab's own license.
