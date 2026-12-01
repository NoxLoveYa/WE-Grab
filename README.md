# WE-Grab

WE-Grab is a small Windows app that captures [Wallpaper Engine](https://www.wallpaperengine.io/)'s live, fully
rendered wallpaper (all effects) at each monitor's native resolution, without touching your screen. It saves a still
(PNG, JPG, WebP) or a clip (MP4, WebM, GIF, lossless MKV), with an optional seamless loop and an option to crop out
desktop icons.

<!-- Screenshot placeholder: docs/screenshot.png (add once a showcase wallpaper is picked) -->

## How it works

- WE-Grab opens one Windows.Graphics.Capture session on the desktop window (**Progman**). That window holds the
  wallpaper Windows composes for every monitor, so nothing has to be minimized, moved or focused.
- It never sends input and never changes a Wallpaper Engine setting. The cursor and the capture border are turned off.
- Each monitor is cropped on the GPU, so a capture is exactly that monitor's native pixels.
- Clips are recorded losslessly in real time, then encoded to the chosen format in a second pass (that is where the
  loop crossfade, the scaling and the GIF palette happen).
- Needs **Windows 11 24H2 or newer**: older builds host the wallpaper in a different window tree.

The design notes are in [docs/PLAN.md](docs/PLAN.md).

## Requirements

- Windows 11 24H2 or newer (x64) and Wallpaper Engine (Steam).
- The **WebView2 Runtime**. Windows 11 includes it. On Windows 10 install it from
  <https://developer.microsoft.com/microsoft-edge/webview2/> (the installer from the release handles this too).
- To develop: Rust 1.85 or newer, Node 22 and the WebView2 runtime.

## Install and portable use

Each release has an installer (`WE-Grab_<version>_x64-setup.exe`) and a portable zip
(`WE-Grab_<version>_x64-portable.zip`).

**Portable.** Unzip anywhere and run `we-grab.exe`. The zip contains an empty file named `portable` next to the exe:
as long as that file (or a folder named `data`) is there, WE-Grab keeps its settings in `data\settings.json` and
WebView2's profile in `data\webview`, and writes nothing to `%APPDATA%`. If `data\` isn't writable (a read-only drive),
it falls back to `%APPDATA%` and shows a warning. Clips are still recorded in `%TEMP%\we-grab` while they run.
Delete the `portable` file to switch a copy back to the normal locations.

**SmartScreen.** The builds are not code-signed, so Windows SmartScreen may say "Windows protected your PC / unknown
publisher". Choose *More info* > *Run anyway* if you trust where you got the file.

**One window at a time.** An installed copy and a portable copy share one single-instance lock: starting the second
one only brings the running window to the front.

## Develop

```
npm install
npm run tauri dev
```

`npm run tauri dev` runs `scripts/fetch-ffmpeg.ps1` first. It downloads the pinned ffmpeg 9.1 build from gyan.dev,
checks its SHA-256 and stores the SHA-256 of the extracted `ffmpeg.exe` in a stamp file (git-ignored); every run
re-hashes the exe against the stamp, so a replaced or damaged binary is fetched again. `npm run fetch-ffmpeg -- -Force`
re-fetches it. This download is for local development only; release builds use the custom build described below.

## Build

```
scripts/build-release.ps1              # exe + NSIS installer, with build paths remapped
scripts/package-portable.ps1           # WE-Grab_<version>_x64-portable.zip from that build
```

`build-release.ps1` runs `npm run tauri build` with `--remap-path-prefix` flags (your cargo, rustup and checkout
folders become `/cargo`, `/rustup` and `/src`) and then fails if `we-grab.exe` still contains your user name or the
repo path. Plain `npm run tauri build` works too but embeds those paths in the exe.

The installer lands in `src-tauri/target/release/bundle/nsis/`, the portable zip in
`src-tauri/target/release/bundle/portable/`. Both ship `we-grab.exe`, `ffmpeg.exe`, `LICENSE` and a `licenses/`
folder side by side.

### Releases (GitHub Actions)

Pushing a tag `v<version>` (it must match the version in `tauri.conf.json`, `package.json` and `Cargo.toml`) runs
`.github/workflows/release.yml`; **Run workflow** does the same but only uploads artifacts. It

1. builds a minimal GPL `ffmpeg.exe` from source (`.github/workflows/ffmpeg.yml`, see below) and smoke-tests it with
   every command line the app uses (`scripts/smoke-ffmpeg.ps1`);
2. puts it in place as the sidecar, copies the license texts of ffmpeg, x264, libvpx, libwebp and zlib into `licenses/`,
   then runs `npm run build`, the unit tests, clippy and `scripts/build-release.ps1` (path remapping + leak check);
3. packages the installer and the portable zip, checks both with `scripts/check-release.ps1` (the CI ffmpeg by hash,
   all license files) and writes `SHA256SUMS.txt`;
4. for a tag, creates a **draft** GitHub release with the installer, the zip, `ffmpeg-sources-<version>.tar.xz` and
   `SHA256SUMS.txt`. Nothing is published until you publish the draft.

**The release ffmpeg.** `ci/ffmpeg/versions.env` pins every input: FFmpeg (tarball + SHA-256), x264 and libvpx and
libwebp (git commit, tag where there is one) and zlib (tarball + SHA-256). `ci/ffmpeg/build.sh` cross-compiles them on
Ubuntu with mingw-w64 into one static `ffmpeg.exe` that is configured with `--disable-everything` and enables only the
encoders, decoders, muxers, filters and protocols the app uses. To rebuild it yourself:

```
sudo apt-get install -y mingw-w64 nasm pkg-config cmake make git curl xz-utils    # Ubuntu 24.04
bash ci/ffmpeg/build.sh                                                           # -> ./ffmpeg-out/
powershell -File scripts/smoke-ffmpeg.ps1 -Ffmpeg ffmpeg-out\ffmpeg.exe           # on Windows
```

`ffmpeg-out/` gets `ffmpeg.exe`, `BUILD-INFO.txt` (versions, commits, hashes, toolchain, configure lines), `licenses/`
and `ffmpeg-sources-<version>.tar.xz` with the exact sources that were compiled. To use a CI- or self-built ffmpeg
locally, copy it to `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe` and set `WEGRAB_SKIP_FFMPEG_FETCH=1` so
`npm run tauri` leaves it alone.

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
| `WEGRAB_FFMPEG` | Debug builds and tests only (release builds ignore it). Use this ffmpeg instead of the bundled one. A path that doesn't exist shows the "ffmpeg is missing" banner. |
| `WEGRAB_EXPECT_ANIMATION` | Set to `1` so the live tests assert the wallpaper moves (distinct frames, loop seam PSNR). |
| `WEGRAB_EXPECT_MONITORS` | Set to `2` so the `layout` live test asserts two 2560×1440 monitors side by side (the second one to the left of the primary). Without it the test only checks the invariants that hold on any layout. |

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
`<wallpaper-title>_M<n>_<yyyymmdd-hhmmss>.<ext>`. The output folder must be a local absolute path (`D:\Clips`, not a
network share or a relative path).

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
  area at the monitor's shape, so the output is smaller than native. If icons cover the whole monitor there is nothing
  to crop to: WE-Grab captures the full monitor and warns.

## Licenses

- **WE-Grab** is free software under the **GNU General Public License, version 3 or (at your option) any later
  version** (SPDX: `GPL-3.0-or-later`). See [LICENSE](LICENSE). It comes with no warranty.
- **FFmpeg.** WE-Grab bundles FFmpeg (https://ffmpeg.org), licensed under **GPL-3.0**. Release builds use a minimal
  custom build made from source in GitHub Actions (see [Releases](#releases-github-actions)), statically linked with
  libx264 (GPL-2.0-or-later), libvpx and libwebp (BSD-3-Clause) and zlib. The exact sources of all of them, the build
  scripts and the configure lines are attached to every GitHub release as `ffmpeg-sources-<version>.tar.xz`, which is
  the Corresponding Source for GPLv3 section 6; `ffmpeg -version` also prints the configuration. WE-Grab runs ffmpeg
  as a separate program over pipes and does not link it. The license texts are in `licenses/` (`ffmpeg-LICENSE.txt`
  and one file per library), and the About dialog has an "Open license files" button. (The ffmpeg that
  `npm run fetch-ffmpeg` downloads for development is gyan.dev's GPLv3 "essentials" build and is not part of releases.)
- Other dependencies keep their own licenses (Tauri, React, windows-rs, windows-capture and so on).
