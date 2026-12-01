# WE-Grab — build plan

WE-Grab is a small Windows desktop app. It captures Wallpaper Engine's live rendered wallpaper (all effects) at each
monitor's native resolution without touching the user's screen. It saves a still or a clip in a chosen format and
folder.

This is the design document the app was built from. Every decision below was final when it was written; where the code has moved on (the bundle identifier, the license, the ffmpeg build, portable mode, the stricter output-folder rules), the code and the README are authoritative.

---

## 0. Key decisions (summary)

| Topic | Decision |
|---|---|
| Stack | Tauri 2 + React 19 + Vite 7 + TypeScript 5 + zustand 5. The look and structure follow a reference Tauri app's title bar and components (§4). |
| Capture | Crate `windows-capture = "=2.0.1"` (NiiightmareXD, MIT, edition 2024, uses `windows 0.62`). One Windows.Graphics.Capture (WGC) session on the **Progman** window, `Bgra8`, no border, no cursor. Each monitor is cropped on the GPU with `CopySubresourceRegion` into a cached staging texture. |
| Pacing | A pacer thread ticks by wall clock at the target fps. On each tick it sends an `Arc` to the newest frame. Repeats cost nothing and drops happen on their own, so the output frame count is exactly `duration × fps`. |
| Clip pipeline | Two stages. **Stage 1** (live) pipes raw `bgr0` frames over stdin to ffmpeg, which writes a lossless temp file (`libx264rgb -qp 0 -preset ultrafast`, MKV). **Stage 2** (offline) builds the final file: scale, seamless loop with `xfade`, two-pass GIF palette and the final codec. |
| Seamless loop | Record `D + F` seconds. Stage 2 opens the temp file twice: `trim=start_frame=K` crossfades (`xfade=fade`) into `trim=end_frame=K`. The output is exactly `D` s and its last frame flows into its first. No frames are held in RAM. |
| Icon crop | Icon rects come from **UI Automation** on `SysListView32`. This is the documented cross-process way: no `VirtualAllocEx`/`WriteProcessMemory` into explorer, so antivirus doesn't flag it as injection. The app then finds the largest rectangle with the monitor's aspect ratio that avoids every icon (exact candidate-edge search plus binary search). A monitor without icons is reported "clean". |
| Lossless format | **FFV1** in MKV: level 3, intra-only, CRC on each slice, RGB `bgr0`. It is frame-exact, archival (RFC 9043) and editable. `libx264rgb -qp 0` is used only for the internal temp file, because it is fast. |
| ffmpeg | gyan.dev **ffmpeg 9.1 "essentials"** static build, **GPLv3**: it includes libx264, libvpx and libwebp. The pinned zip SHA-256 is `b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd`. It ships as a Tauri `externalBin` named `binaries/ffmpeg-x86_64-pc-windows-msvc.exe`, which is git-ignored and fetched by `scripts/fetch-ffmpeg.ps1`. Rust spawns it with `std::process::Command`, not plugin-shell. |
| UI | Reference-app title bar with brand, status, Settings and the primary **Capture/Record** button. A monitor panel shows live thumbnails at 4 fps, laid out like Windows display settings. An output panel holds Still/Clip, format, quality, duration, fps, size, loop, icon crop and folder. The footer shows progress and toasts. |
| Settings | Stored in `%APPDATA%\io.github.noxloveya.wegrab\settings.json` (or `<exe dir>\data\settings.json` in portable mode) and written by Rust. The folder picker is `tauri-plugin-dialog`. |

---

## 1. Requirements and constraints

### From the brief

1. Capture WE's live output per monitor at native resolution. No minimizing, no Win+D, no input, no WE setting changes,
   no visible border and no cursor.
2. Stills: PNG, JPG, WebP. Clips: WebM (VP9), MP4 (H.264), GIF, lossless MKV.
3. Clip options: duration, fps, output scale (native / 1080p / 720p / custom width keeping aspect), seamless loop with
   adjustable fade, crop out desktop icons, open folder when done.
4. Monitor picker with a live, low-fps preview. CPU must stay low when idle, and the preview stops when the window is
   hidden.
5. Progress (elapsed, frames, ffmpeg progress), cancel and errors. Errors cover: WE not running, Progman not capturable,
   ffmpeg missing or failed, disk full.
6. File name `<wallpaper-title>_<monitor>_<timestamp>.<ext>`, sanitized. The output folder is persisted.
7. ffmpeg is bundled as a sidecar, fetched and verified by a script, and git-ignored.
8. Not wanted: tray or autostart.

### Facts found on the development machine (Windows 11 24H2 or newer, two 2560×1440 monitors)

- Window tree: `Progman "Program Manager"` covers the whole virtual desktop, rect `(-2560,0)-(2560,1440)`. Its
  children are `SHELLDLL_DefView > SysListView32` (the icons) and `WorkerW`. The `WorkerW` holds windows owned by
  `wallpaper64.exe`: `WPEDesktopDX11Window "WPELiveWallpaper"` on the primary monitor and
  `WPECloneView "Wallpaper Engine Clone View"` on the secondary.
- WGC on the WPE windows or on WorkerW fails with `ItemConvertFailed`, because they are child windows. WGC on
  **Progman works**. It returns the DWM-composed desktop, excludes other apps' windows and includes desktop icons.
- WE frames arrive unevenly, about 50 fps, with gaps when nothing changes.
- WE config: `<install>\config.json`.
  - The top-level key `"?installdirectory"` holds the install path. The other top-level keys are users, for example
    `"Tester"`.
  - `<user>.general.wallpaperconfig.layout` is `2` in the clone layout. `<user>.general.wallpaperconfig.selectedwallpapers`
    is `{ "Monitor0": { "file": "C:/…/workshop/content/431960/1234567890/scene.pkg" } }`.
  - Playback settings live in **`<user>.general.user`**, not in `general`. Their values are `"run"`, `"pause"` or
    `"stop"`. Keys: `playbackmaximized`, `playbackfullscreen`, `playbackfocus`, `playbackother` (may be absent),
    `fps` (for example 60) and `monitormap`.
  - `monitormap` is keyed by monitor device path with `/` instead of `\`, for example
    `//?/DISPLAY#ABC1234#1&1&0&UID1#{e6f07b5f-…}`. Each entry has `location`, `absx`, `absy`, `relx` and
    `rely`. In the clone layout the primary has `location: 0` and the secondary (left) has `location: 1`, so `location` is the `N`
    in `MonitorN` (§8.3).
- Toolchain: rustc 1.100.1, node 22.23, npm 10.9. windows-capture 2.0.1 needs Rust ≥ 1.85 (edition 2024).
- Reference-app resolved versions: tauri 2.12.2, @tauri-apps/api 2.12.2, react 19.3, vite 7.3, zustand 5.0.15,
  windows 0.62.2.

### Non-goals

- Audio.
- Capturing all monitors into one file.
- Tray, autostart, installer signing.
- Changing WE settings.
- HDR-accurate output (§15).

---

## 2. Architecture

```
React UI (zustand store) ──invoke──▶ commands.rs ──▶ AppState { preview, job, settings, ffmpeg }
      ▲   events: preview-frame, desktop-changed, job                     │
      │                                                                   │
      │      ┌────────────── preview.rs ──────────────┐                    │
      │      │ WGC session on Progman, MinUpdate 250ms│                    │
      └──────┤ full-frame readback → per-monitor box  │                    │
             │ downscale → JPEG q75 → base64 → emit   │                    │
             └────────────────────────────────────────┘                    │
                                                                           ▼
 job.rs thread ── discover desktop (win/desktop.rs, win/monitors.rs, we.rs, win/icons.rs, crop.rs)
   │
   ├─ STILL: capture.rs session → first stable frame → ffmpeg (stdin rawvideo) → png/jpg/webp
   │
   └─ CLIP  Stage 1 (real time)
          WGC thread (capture.rs::RecordHandler)
             on_frame_arrived: GPU crop → staging Map → copy into pooled Vec → latest = Arc
          pacer thread: every 1/fps (wall clock) send Arc(latest) ─▶ bounded channel (cap = pool size)
          writer thread: write_all(frame) ─▶ ffmpeg stdin ─▶ libx264rgb qp0 → %TEMP%\we-grab\job-…\capture.mkv
          stdout reader: -progress pipe:1   stderr reader: ring buffer (last 64 lines)
        Stage 2 (offline, BELOW_NORMAL priority)
          ffmpeg -i capture.mkv [-i capture.mkv] → filter graph (trim/xfade loop, scale, color) → final codec
          GIF: pass A palettegen → palette.png, pass B paletteuse
        rename <name>.partial.<ext> → <name>.<ext>, delete temp dir, emit job:done
```

### Threads per clip job

| Thread | Owns | Blocks on |
|---|---|---|
| job | orchestration, `CaptureControl`, ffmpeg `Child` | joins |
| WGC (`start_free_threaded`) | D3D11 context, staging texture | message loop (never blocks in the callback) |
| pacer | frame clock | `sleep` (≤20 ms slices) and `send_timeout(50 ms)` |
| writer | `ChildStdin` | `write_all` (pipe backpressure) |
| ffmpeg stdout | progress parser | `read_line` |
| ffmpeg stderr | ring buffer | `read_line` |

### Backpressure and memory

- Frame buffers come from a pool of `K` `Vec<u8>`s. `K = clamp(256 MiB / frame_bytes, 4, 32)`. Examples:
  - 2560×1440: 14.75 MB per frame → K = 17 → at most 250 MB.
  - 3840×2160: 33.2 MB per frame → K = 7 → at most 232 MB.
- The WGC callback takes a buffer with `try_recv`. If the pool is empty, the arrival is dropped and counted as
  `dropped`. The callback never blocks.
- The pacer's channel is `bounded(K)`. If the writer falls behind, `send` blocks and the pacer misses ticks. On the
  next tick it sends one frame per missed tick, repeating the newest frame, and counts them as `late`. The frame
  count and the clip's timing stay correct; the motion judders. Above 2 % late, the job adds a warning.
- Pipe throughput: 2560×1440×4×60 = 885 MB/s. Windows anonymous pipes manage that with 14 MB writes. 4K60 needs 2 GB/s
  and may not keep up (§15).
- The temp file adds disk use instead of RAM. Estimate: `W·H·frames·0.5 bytes`, which assumes ≤ 4 bits/pixel for
  x264 qp0 ultrafast on wallpaper content.
  - 2560×1440 at 30 fps for 11 s ≈ 0.6 GB.
  - At 60 fps for 30 s ≈ 3.3 GB.
  - The job checks free space before it starts and every second while it records.

### Why the stage-1 temp file

These options were rejected:
- Keeping the first `F` seconds in RAM for the loop costs 885 MB per second at 1440p60.
- Encoding VP9 or GIF live cannot keep up at 1440p.
- A one-pass GIF with `split` buffers every frame inside the filter graph, about 4 GB for 10 s of 1440p30.

The temp file separates real-time capture from slow encoders. It makes the loop and the GIF palette ordinary
second-pass filters. It also gives one code path for every clip format. The cost is one extra encode pass, shown as
the "Encoding" phase.

---

## 3. File tree

```
WE-Grab\
├─ docs/PLAN.md                    (this file)
├─ LICENSE                         (GPL-3.0)
├─ README.md
├─ .gitignore
├─ .gitattributes                  (*.ps1 text eol=crlf; * text=auto)
├─ package.json
├─ package-lock.json
├─ index.html
├─ vite.config.ts
├─ tsconfig.json
├─ app-icon.svg                    (source for `npm run tauri icon`)
├─ scripts/
│  ├─ fetch-ffmpeg.ps1             (downloads + verifies pinned ffmpeg; idempotent)
│  └─ verify.ps1                   (unit tests + live tests + build check)
├─ tools/                          (git-ignored: ffprobe.exe for tests)
├─ src/
│  ├─ main.tsx                     (copy from the reference app)
│  ├─ App.tsx
│  ├─ api.ts
│  ├─ store.ts
│  ├─ format.ts                    (format metadata, defaults, size/estimate math — pure)
│  ├─ styles.css                   (reference-app styles, trimmed + WE-Grab additions)
│  └─ components/
│     ├─ TitleBar.tsx              (adapted)
│     ├─ Popover.tsx               (verbatim copy)
│     ├─ Select.tsx                (verbatim copy)
│     ├─ Icon.tsx                  (copy + new icons)
│     ├─ Toast.tsx                 (adapted: action button instead of undo)
│     ├─ Slider.tsx                (range input with --p fill, from FilterCard pattern)
│     ├─ Segmented.tsx
│     ├─ MonitorPicker.tsx
│     ├─ OutputPanel.tsx
│     ├─ FolderField.tsx
│     ├─ JobFooter.tsx
│     └─ AboutModal.tsx
└─ src-tauri/
   ├─ Cargo.toml
   ├─ build.rs
   ├─ app.manifest                 (PerMonitorV2 + common controls v6)
   ├─ tauri.conf.json
   ├─ capabilities/default.json
   ├─ icons/                       (generated by `npm run tauri icon app-icon.svg`)
   ├─ binaries/                    (git-ignored: ffmpeg-x86_64-pc-windows-msvc.exe, .ffmpeg-version)
   ├─ licenses/                    (committed: ffmpeg-LICENSE.txt, NOTICE.txt; the dev fetch also writes an ignored ffmpeg-build-README.txt)
   ├─ tests/
   │  ├─ fixtures/we_config.json   (anonymized copy of the structure in §1)
   │  ├─ fixtures/libraryfolders.vdf
   │  └─ live.rs                   (#[ignore] tests that need a desktop session)
   └─ src/
      ├─ main.rs                   (calls we_grab_lib::run())
      ├─ lib.rs                    (run(), module tree, AppState)
      ├─ commands.rs
      ├─ error.rs
      ├─ settings.rs
      ├─ naming.rs
      ├─ crop.rs                   (pure geometry)
      ├─ we.rs                     (WE install + config)
      ├─ capture.rs                (WGC handlers, readback, frame pool)
      ├─ pacer.rs
      ├─ ffmpeg.rs                 (locate, args, spawn, progress, stderr classify)
      ├─ job.rs
      ├─ preview.rs
      └─ win/
         ├─ mod.rs                 (wide strings, dpi, local time, free space, job object, explorer)
         ├─ desktop.rs             (Progman/WorkerW/WPE/SysListView32 discovery)
         ├─ monitors.rs            (EnumDisplayMonitors + QueryDisplayConfig)
         └─ icons.rs               (UI Automation)
```

---

## 4. Scaffold from the reference app

Read the reference app; do not modify it. Copy or adapt as follows.

| Reference-app file | WE-Grab file | Action |
|---|---|---|
| `package.json` | same | Set name `we-grab`, version `0.1.0`. Add `@tauri-apps/plugin-dialog ^2`. Add scripts `"pretauri"` and `"fetch-ffmpeg"` (§5.2). |
| `index.html` | same | Title `WE-Grab`. |
| `vite.config.ts`, `tsconfig.json` | same | Verbatim. |
| `src/main.tsx` | same | Verbatim. |
| `src/styles.css` | same | Copy. **Delete** these sections: meters (`.meters*`, `.meter*`, `.track*`, `.ticks*`, `.footer .meters`); chain (`.chain*`, `.terminal*`, `.step*`, `.num`, `.card*`, `.grip*`, `.chain-label`); presets (`.presets-menu`, `.pm-list`, `.pm-row*`, `.pm-load*`, `.pm-save*`, `.preset-trigger*`, `.pt-*`, `.add-menu`); `.devices*`. **Keep** tokens, base, scrollbar, `.scroll`, `.footer`, `.app`, title bar, `.pop*`, `.pm-item*`, `.pm-check`, `.pm-name`, `.pm-empty`, `.pm-sep`, `.icon`, `.wc*`, controls, `.select*`, `.opt*`, banners, `.panel`, `.label`, `.switch*`, `.params*`, range input, `button.link`, dialog, `.progress*`, toast, media queries (minus removed selectors). Add §10.5. |
| `src/components/Popover.tsx` | same | Verbatim. |
| `src/components/Select.tsx` | same | Verbatim. Fix the placeholder default to `"Select…"` (U+2026); the file shows mojibake when read with the wrong encoding, so save as UTF-8. |
| `src/components/Icon.tsx` | same | Copy. Add the paths in §10.4. |
| `src/components/Toast.tsx` | same | Adapt: replace `undo` with `notice.action?: { label, run }` (§10.4). |
| `src/components/TitleBar.tsx` | same | Adapt (§10.4). Keep the window-controls block, the maximize sync and the `Setting` row component verbatim. |
| `src/App.tsx`, `store.ts`, `api.ts` | same | Rewrite, keeping the patterns: init-once ref guard, `say()`/`fail()` helpers, `api` object of typed `invoke`/`listen` wrappers. |
| `src-tauri/build.rs` | same | Adapt to embed the manifest (§5.4). |
| `src-tauri/Cargo.toml` | same | Rewrite (§5.1). Keep `[profile.release] strip = true` and `[profile.dev] opt-level = 2`. Frame copies are slow at opt-level 0. |
| `src-tauri/tauri.conf.json` | same | Adapt (§5.3). Keep window `decorations:false`, `transparent:true`, `windowEffects acrylic`, `theme Dark`, `visible:false` (shown in setup). |
| `src-tauri/capabilities/default.json` | same | Copy. Add `"dialog:allow-open"`. |
| `src-tauri/src/main.rs` | `lib.rs` + `main.rs` | Keep the `show_main` helper and the single-instance plugin (release only). **Drop** tray, autostart and close-to-tray. |
| `src-tauri/icons/` | — | Do **not** copy. Generate with `npm run tauri icon app-icon.svg` (§13 step 13). |
| `.gitignore` | same | Extend (§5.5). |

---

## 5. Dependencies and config

### 5.1 `src-tauri/Cargo.toml`

```toml
[package]
name = "we-grab"
version = "0.1.0"
edition = "2021"

[lib]
name = "we_grab_lib"
crate-type = ["rlib"]

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = [] }
tauri-plugin-dialog = "2"
tauri-plugin-single-instance = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
crossbeam-channel = "0.5"
image = { version = "0.25", default-features = false, features = ["jpeg"] }
base64 = "0.22"
windows-capture = "=2.0.1"
# MUST stay on 0.62: windows-capture 2.0.1 exposes windows-0.62 D3D11 types (Frame::as_raw_texture etc.).
# Do not bump to the latest `windows` even though newer versions exist.
windows = { version = "0.62", features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Graphics_Dxgi_Common",
    "Win32_Graphics_Direct3D11",
    "Win32_Devices_Display",
    "Win32_UI_WindowsAndMessaging",
    "Win32_UI_HiDpi",
    "Win32_UI_Accessibility",
    "Win32_System_Com",
    "Win32_System_Variant",
    "Win32_System_Threading",
    "Win32_System_JobObjects",
    "Win32_System_Registry",
    "Win32_System_SystemInformation",
    "Win32_Storage_FileSystem",
    "Win32_Security",
] }

[profile.release]
strip = true

[profile.dev]
opt-level = 2
```

Versions current on 2026-12-01: tauri 2.13.0, tauri-plugin-dialog 2.9.0, tauri-plugin-single-instance 2.5.5,
crossbeam-channel 0.5.17, image 0.25.10, base64 0.22.1, thiserror 2.0.21.

base64 0.23 exists. 0.22 is pinned because its `Engine` API is the well-known one; 0.23 is also fine if it compiles
unchanged.

### 5.2 `package.json`

```json
{
  "name": "we-grab",
  "private": true,
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "tsc && vite build",
    "fetch-ffmpeg": "powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1",
    "pretauri": "powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1",
    "tauri": "tauri"
  },
  "dependencies": {
    "@tauri-apps/api": "^2",
    "@tauri-apps/plugin-dialog": "^2",
    "react": "^19",
    "react-dom": "^19",
    "zustand": "^5"
  },
  "devDependencies": {
    "@tauri-apps/cli": "^2",
    "@types/react": "^19",
    "@types/react-dom": "^19",
    "@vitejs/plugin-react": "^5",
    "typescript": "^5",
    "vite": "^7"
  }
}
```

`pretauri` runs before every `npm run tauri …`. The script exits in under 1 s when the stamp matches, so a fresh clone
gets ffmpeg on the first `npm run tauri dev`. `tauri-build` fails if an `externalBin` file is missing.

### 5.3 `src-tauri/tauri.conf.json`

```json
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "WE-Grab",
  "version": "0.1.0",
  "identifier": "io.github.noxloveya.wegrab",
  "build": {
    "beforeDevCommand": "npm run dev",
    "devUrl": "http://localhost:1420",
    "beforeBuildCommand": "npm run build",
    "frontendDist": "../dist"
  },
  "app": {
    "windows": [
      {
        "title": "WE-Grab",
        "visible": false,
        "width": 980,
        "height": 740,
        "minWidth": 760,
        "minHeight": 560,
        "dragDropEnabled": false,
        "theme": "Dark",
        "decorations": false,
        "transparent": true,
        "windowEffects": { "effects": ["acrylic"] }
      }
    ],
    "security": { "csp": null }
  },
  "bundle": {
    "active": true,
    "targets": ["nsis"],
    "externalBin": ["binaries/ffmpeg"],
    "resources": ["licenses/*"],
    "icon": ["icons/32x32.png", "icons/128x128.png", "icons/128x128@2x.png", "icons/icon.ico"]
  }
}
```

`nsis` only, so the build needs no WiX download.

`capabilities/default.json` permissions: `core:default`, `core:window:allow-minimize`,
`core:window:allow-toggle-maximize`, `core:window:allow-close`, `core:window:allow-start-dragging`,
`core:window:allow-internal-toggle-maximize`, `dialog:allow-open`.

### 5.4 DPI manifest (`src-tauri/app.manifest` + `build.rs`)

```xml
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*" />
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
```

```rust
// build.rs
fn main() {
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("tauri build");
}
```

The common-controls dependency must stay, because Tauri's default manifest has it and overriding drops it. Test
binaries get no manifest, so `win::ensure_dpi_aware()` (§8.2) is also called at the start of `run()` and of every
live test.

### 5.5 `.gitignore`

```
node_modules
dist
src-tauri/target
src-tauri/gen
src-tauri/binaries/ffmpeg-*.exe
src-tauri/binaries/.ffmpeg-version
tools/
portable
.openchamber
```

Keep `src-tauri/binaries/.gitkeep` committed so the folder exists.

---

## 6. ffmpeg sidecar

### 6.1 Build choice and license

- Use **gyan.dev release "essentials", ffmpeg 9.1** (release date 2026-11-20, FFmpeg commit `74e4393595`). It is
  static, 64-bit and **GPLv3**.
- It contains every encoder the app needs: `libx264`, `libx264rgb`, `libvpx-vp9`, `libwebp`, `ffv1`, `png`, `mjpeg`
  and `gif`.
- URLs:
  - primary: `https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip`
  - fallback: `https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip`
- SHA-256 of the zip: `b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd` (size 119,467,219 bytes).
  The same hash is published at gyan.dev and in GitHub's asset digest.
- Use the zip, not the 7z, so the script needs no 7-Zip.
- **Why GPL:** libx264 is GPL. The LGPL alternative (BtbN lgpl) has no x264, so MP4 would need `h264_mf`, which gives
  lower and hardware-dependent quality.
- **Consequence:** WE-Grab runs ffmpeg as a separate program over pipes and does not link it. That counts as "mere
  aggregation", so WE-Grab's own code is not bound by ffmpeg's license (decided: WE-Grab is GPL-3.0-or-later). Anyone who
  *distributes* WE-Grab with ffmpeg.exe must:
  1. ship the GPLv3 text, as `licenses/ffmpeg-LICENSE.txt` (copied from the zip);
  2. state that ffmpeg is GPLv3 and where its source is (About modal and README);
  3. provide the Corresponding Source on request or alongside, under GPLv3 §6. Recommendation: attach the FFmpeg
     9.1 source tarball (`https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz`) and gyan's `README.txt` to every published
     release. That README lists the exact configure flags and library versions. Linking to gyan alone is weaker,
     because the distributor stays responsible for the source being available.
- Credit text, used in About and README: "This app bundles FFmpeg 9.1 (https://ffmpeg.org), built by Gyan Doshi
  (https://www.gyan.dev/ffmpeg/builds/), licensed under GPLv3. It includes x264, libvpx and libwebp. Source:
  https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz; build configuration: licenses/ffmpeg-build-README.txt."
- **Release builds.** Releases ship a minimal custom ffmpeg built from source in GitHub Actions (libx264, libvpx and libwebp plus the built-in encoders) instead of gyan's build; the exact source and build configuration are attached to each GitHub release. The credit text in About, NOTICE and README says so generically. The gyan build above is what `scripts/fetch-ffmpeg.ps1` downloads for local development.
- Installer size grows by roughly the size of `ffmpeg.exe` (on the order of 100 MB uncompressed; the fetch script
  prints the exact size).

### 6.2 `scripts/fetch-ffmpeg.ps1`

Behaviour, in order:

1. Settings: `$ErrorActionPreference='Stop'`, `$ProgressPreference='SilentlyContinue'`.
2. Parameter `-Force`.
3. Constants: `$Version='9.1'`, `$Sha='b9bbbb3a…58fd'`, the two URLs above.
4. Paths, relative to `$PSScriptRoot\..`:
   - `src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe`
   - `src-tauri\binaries\.ffmpeg-version`
   - `tools\ffprobe.exe`
   - `src-tauri\licenses\`
5. Skip check: if both exes exist and the stamp equals `"$Version $Sha"`, print `ffmpeg 9.1 present` and exit 0
   (unless `-Force`).
6. Create a new empty dir `$env:TEMP\wegrab-ffmpeg-<guid>`. Download the primary URL there with
   `Invoke-WebRequest -UseBasicParsing`. On failure, use the fallback.
7. Compute `Get-FileHash -Algorithm SHA256`. On mismatch, throw `SHA-256 mismatch` and delete the file.
8. `Expand-Archive` into `<tmp>\x`. Locate `bin\ffmpeg.exe` and `bin\ffprobe.exe` with
   `Get-ChildItem -Recurse -Filter`. Copy them to their targets. Copy `LICENSE*` to
   `licenses\ffmpeg-LICENSE.txt` and `README.txt` to `licenses\ffmpeg-build-README.txt`.
9. Verify. Run with full paths and do not `cd` into the extracted dir:
   - The first line of `& $bin -hide_banner -version` must contain `ffmpeg version 9.1`.
   - `& $bin -hide_banner -encoders` must contain each of `libx264 `, `libx264rgb`, `libvpx-vp9`, `libwebp `, `ffv1`,
     ` png `, `mjpeg`, ` gif `. Otherwise throw.
   - Print the size of `ffmpeg.exe` in MB.
10. Write the stamp. Remove the tmp dir in a `finally` block.

`src-tauri/licenses/NOTICE.txt` is committed and holds the credit text from §6.1.

### 6.3 Locating and spawning (`ffmpeg.rs`)

```rust
pub fn locate() -> Result<PathBuf, AppError>
```

Search order:

1. env `WEGRAB_FFMPEG` (tests and simulation; honoured in debug builds only, release builds ignore it);
2. `current_exe().parent()/ffmpeg.exe`. Tauri copies `externalBin` there, without the target triple, in both
   `tauri dev` (`target/debug/`) and the installed app;
3. debug builds only (`cfg!(debug_assertions)`): `env!("CARGO_MANIFEST_DIR")/binaries/ffmpeg-x86_64-pc-windows-msvc.exe`.

If none exists, return `ErrorKind::FfmpegMissing`.

- `fn version(path) -> Result<String>` runs `-hide_banner -version` and returns the first line. It is cached in
  `AppState`.
- Spawn with `std::process::Command`:
  - `creation_flags(CREATE_NO_WINDOW 0x0800_0000)`, plus `BELOW_NORMAL_PRIORITY_CLASS 0x4000` for stage 2 and GIF
    passes;
  - stdin `piped()` for stdin inputs, otherwise `null()` plus the `-nostdin` arg;
  - stdout `piped()` for progress, stderr `piped()`.
- Immediately after spawn, assign the child to a process-wide **Job Object** with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. It is created once in `win::kill_on_close_job()`. If WE-Grab crashes or is
  killed, ffmpeg dies too.
- Drain stdout and stderr on their own threads, always. Otherwise ffmpeg can deadlock on a full pipe.
- Do **not** use tauri-plugin-shell. Its `CommandChild::write` copies every buffer through an async channel, and 885 MB/s
  of frames does not belong there.

### 6.4 Progress parsing

Every invocation uses the common prefix `-hide_banner -loglevel error -nostats -progress pipe:1 -y`. stdout then carries
only `key=value` blocks, and stderr carries only errors.

This deliberately differs from the brief's suggested `pipe:2`: keeping progress and errors on separate pipes needs no
demuxing.

```rust
pub struct FfProgress { pub frame: u64, pub out_time_us: i64, pub speed: Option<f32>, pub end: bool }
pub fn parse_progress_line(line: &str, acc: &mut FfProgress) -> bool
```

The function returns true when a `progress=continue|end` line closes a block. Treat `out_time_us=N/A` as 0.

```rust
pub fn classify_stderr(tail: &[String]) -> ErrorKind
```

- `/No space left on device|There is not enough space/i` → `DiskFull`;
- anything else → `FfmpegFailed`.

---

## 7. Formats: exact ffmpeg arguments

Notation:
- `P` = common prefix (§6.4).
- `{W}x{H}` = crop size; it is always even (§8.4).
- `{w}x{h}` = output size after scaling; also even.
- `SCALE` = `scale={w}:{h}:flags=lanczos`, present only when scaling.
- Every input is declared `bgr0`, so WGC's alpha byte is ignored.

### 7.1 Stills (one ffmpeg, the frame on stdin)

```
P -f rawvideo -pix_fmt bgr0 -video_size {W}x{H} -i pipe:0 -frames:v 1 [-vf SCALE] <codec args> <out>
```

| Format | Codec args | UI control (default) |
|---|---|---|
| PNG | `-c:v png -pred mixed -pix_fmt rgb24 -update 1 -f image2` | none (lossless) |
| JPG | `-c:v mjpeg -q:v {qv} -pix_fmt yuvj444p -update 1 -f image2`, with `qv = clamp(round(2 + (100-q)·29/99), 2, 31)` | Quality 50–100 (**92** → qv 4) |
| WebP lossy | `-c:v libwebp -lossless 0 -quality {q} -compression_level 6 -preset picture -pix_fmt yuv420p -f webp` | Quality 50–100 (**90**) |
| WebP lossless | `-c:v libwebp -lossless 1 -quality 100 -compression_level 6 -pix_fmt bgra -f webp` | "Lossless" switch (**off**) |

- JPEG uses full-range BT.601, which is ffmpeg's default RGB→YUVJ conversion and matches JFIF.
- If ffmpeg 9.1 rejects `yuvj444p` (deprecated pixel format), use `-pix_fmt yuv444p -color_range pc` instead. Step 7's
  check decides which.
- WebP lossy is BT.601 limited by spec, which is ffmpeg's default, so no matrix override is needed.

### 7.2 Clip stage 1 (live, temp file)

```
P -f rawvideo -pix_fmt bgr0 -video_size {W}x{H} -framerate {fps} -i pipe:0
  -c:v libx264rgb -preset ultrafast -qp 0 -g {fps} -pix_fmt bgr0 -f matroska {tmp}\capture.mkv
```

- `-g {fps}` gives a 1 s GOP, so stage 2's `trim` decodes cheaply.
- Frames written = `N + K`, where `N = round(D·fps)` and `K = loop ? round(F·fps) : 0`.

### 7.3 Clip stage 2 filter graph (shared builder)

```rust
pub fn video_graph(n: u64, k: u64, fps: u32, scale: Option<(u32,u32)>, post: &str) -> String // output label [v]
```

**Without loop (k = 0):**

```
[0:v]{SCALE,}{post}[v]
```

Use `null` if both parts are empty. Strip any trailing comma.

**With loop:** use two inputs, both `-i {tmp}\capture.mkv`. Let `F = k/fps` and `O = (n-k)/fps`, both printed with
`{:.6}`.

```
[0:v]trim=start_frame={k},setpts=PTS-STARTPTS{,SCALE}[a];
[1:v]trim=end_frame={k},setpts=PTS-STARTPTS{,SCALE}[b];
[a][b]xfade=transition=fade:duration={F}:offset={O}{,post}[v]
```

Why it is exact:
- `[a]` holds recorded frames `k … n+k-1`, which is `n` frames.
- `xfade` starts blending `[a]`'s last `k` frames into `[b]` (recorded frames `0 … k-1`) at offset `O`.
- Output length = `O + F = n/fps`, so the output is exactly `n` frames.
- The output ends on recorded frame `k-1` and starts on recorded frame `k`, so the seam is one ordinary frame step.

Opening the file twice instead of using `split` avoids buffering the first `F` seconds inside the graph. ffmpeg only
pulls input 1 once `xfade` reaches its offset. The worst case, if it reads ahead anyway, is `k` frames.

UI constraint: `0.2 ≤ F ≤ min(3, D/2)`, step 0.1; default 1.0 s.

### 7.4 Clip stage 2 per format

Inputs: `IN = -nostdin -i {tmp}\capture.mkv [-i {tmp}\capture.mkv]`.

YUV post filter: `POST_YUV = scale=out_color_matrix=bt709:out_range=tv,format=yuv420p`. Without it, ffmpeg uses BT.601
and the colours shift.

Color tags: `TAGS = -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv`.

| Format | Args after `P IN` | UI control (default) |
|---|---|---|
| MP4 (H.264) | `-filter_complex "{graph(post=POST_YUV)}" -map "[v]" -an -c:v libx264 -preset slow -crf {crf} -profile:v high -pix_fmt yuv420p TAGS -movflags +faststart -f mp4 {out}` | CRF 12–30 (**18**), "lower = better, bigger" |
| WebM (VP9) | `-filter_complex "{graph(post=POST_YUV)}" -map "[v]" -an -c:v libvpx-vp9 -crf {crf} -b:v 0 -deadline good -cpu-used 4 -row-mt 1 -tile-columns 2 -auto-alt-ref 1 -lag-in-frames 25 -pix_fmt yuv420p TAGS -f webm {out}` | CRF 15–50 (**28**) |
| GIF pass A | `-filter_complex "{graph(post='')};[v]palettegen=max_colors={c}:stats_mode=diff[p]" -map "[p]" -frames:v 1 -update 1 -f image2 {tmp}\palette.png` | Colors 32–256 (**256**) |
| GIF pass B | `IN -i {tmp}\palette.png -filter_complex "{graph(post='')};[v][{pi}:v]paletteuse=dither={d}:diff_mode=rectangle[o]" -map "[o]" -loop 0 -f gif {out}`, with `pi` = number of capture inputs (1 or 2) | Dither: Smooth `sierra2_4a` (**default**) / Pattern `bayer:bayer_scale=3` / None `none` |
| MKV lossless (FFV1) | `-filter_complex "{graph(post='format=bgr0')}" -map "[v]" -an -c:v ffv1 -level 3 -coder 1 -context 1 -g 1 -slices 16 -slicecrc 1 -pix_fmt bgr0 -f matroska {out}` | none |

Notes:
- **GIF fps** is limited to 10 / 20 / 25 / 50 (default **20**), because GIF delays are whole hundredths of a second.
  Stage 1 records at that fps directly. Progress counts pass A as 0–40 % and pass B as 40–100 %.
- **GIF size** warning: when the output width is above 960, show "Large GIF: expect tens of MB. 720p recommended".
- **VP9** `-cpu-used 4` trades a small amount of quality for about 2× speed at 1440p. `-deadline good` stays.
- **FFV1 versus x264 qp0** as the delivered lossless file. Both are mathematically lossless RGB.
  - FFV1 is intra-only (`-g 1`), so every frame is seekable and editable frame-exact.
  - It has per-slice CRCs and is an IETF archival standard.
  - It decodes in ffmpeg, VLC, mpv, Kdenlive and Shotcut.
  - x264 "High 4:4:4 Predictive" RGB is interframe and badly supported by players and editors.
  - Cost: FFV1 files are larger. The UI shows the estimate in §10.3.
  - If ffmpeg rejects `-pix_fmt bgr0` for FFV1, use `gbrp`. Step 8's ffprobe check decides which.
- **Output scale** (`format.ts` and `job.rs` must agree; Rust is authoritative). `even(x) = max(2, x - x % 2)`.
  Upscaling never happens: if the target is larger than the source, use native.
  - Native → none.
  - 1080p / 720p: target height `t`. If `H ≤ t`, none. Otherwise `h = t` and `w = even(round(W·t/H))`.
  - Custom width `t` (UI 320–7680, step 2): if `W ≤ t`, none. Otherwise `w = even(t)` and `h = even(round(H·t/W))`.

---

## 8. Rust modules

All `#[derive(Serialize)]` structs use `#[serde(rename_all = "camelCase")]`.

### 8.1 `error.rs`

```rust
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind { WeNotRunning, NoDesktopWindow, CaptureUnsupported, CaptureFailed, NoFrames, DisplayChanged,
    FfmpegMissing, FfmpegFailed, DiskFull, Busy, Invalid, Io }

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct AppError { pub kind: ErrorKind, pub message: String, pub detail: Option<String> }
impl AppError { pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self; pub fn detail(self, d: impl Into<String>) -> Self }
impl From<std::io::Error> for AppError // ERROR_DISK_FULL(112)/ERROR_HANDLE_DISK_FULL(39) → DiskFull, else Io
```

User-facing messages (exact text):

| Kind | Message |
|---|---|
| WeNotRunning | "Wallpaper Engine isn't running. Start it, then press Refresh." |
| NoDesktopWindow | "Couldn't find the desktop window (Progman). Is Explorer running?" |
| CaptureUnsupported | "Windows refused to capture the desktop. WE-Grab needs Windows 11 24H2 or newer." |
| CaptureFailed | "Desktop capture failed: {detail}" |
| NoFrames | "No frames came from the desktop for 3 s. Is the screen off or locked?" |
| DisplayChanged | "The display layout changed during capture. Press Refresh and try again." |
| FfmpegMissing | "ffmpeg.exe is missing next to we-grab.exe. Reinstall or re-extract WE-Grab." (debug builds add a `npm run fetch-ffmpeg` hint) |
| FfmpegFailed | "ffmpeg failed: {first stderr line}"; `detail` holds the last 20 stderr lines |
| DiskFull | "Not enough disk space on {drive}: need about {X} GB, {Y} GB free." |
| Busy | "A capture is already running." |

### 8.2 `win/mod.rs`, `win/desktop.rs`, `win/monitors.rs`, `win/icons.rs`

**`win/mod.rs`**

```rust
pub fn ensure_dpi_aware()       // SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); ignore ERROR_ACCESS_DENIED (already set)
pub fn local_timestamp() -> String          // GetLocalTime → "YYYYMMDD-HHMMSS"
pub fn free_bytes(path: &Path) -> io::Result<u64>   // GetDiskFreeSpaceExW on the path (or its nearest existing ancestor)
pub fn kill_on_close_job() -> &'static HANDLE         // OnceLock; CreateJobObjectW + JOBOBJECT_EXTENDED_LIMIT_INFORMATION
pub fn assign_to_job(child: &std::process::Child)
pub fn reveal_in_explorer(path: &Path) -> io::Result<()>  // SHParseDisplayName + SHOpenFolderAndSelectItems (no command line)
pub fn open_dir(path: &Path) -> io::Result<()>            // Command::new("explorer").arg(path); the path must be an existing folder
pub fn process_image_path(pid: u32) -> Option<PathBuf>    // OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION) + QueryFullProcessImageNameW
pub fn reg_string(root: HKEY, sub: &str, value: &str) -> Option<String> // RegGetValueW RRF_RT_REG_SZ
```

The reveal goes through the shell API rather than `explorer /select,"…"`: explorer does not follow the usual argument quoting, and a path must never be able to act as an option. The UI never passes a path to open: `reveal` shows the last finished job's output (kept in `AppState`), and `open_dir` opens the saved output folder. Output folders must be absolute local paths (no relative, no `\\` / UNC), checked when settings are saved and when a job starts.

**`win/desktop.rs`**

```rust
#[derive(Clone, Copy, Serialize)] pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }  // defined in crop.rs, re-used
pub struct WpeWindow { pub hwnd: isize, pub class: String, pub rect: Rect, pub pid: u32 }
pub enum TargetKind { Progman, WorkerW }
pub struct CaptureTarget { pub hwnd: isize, pub rect: Rect, pub kind: TargetKind }
pub struct DesktopWindows {
    pub progman: isize, pub progman_rect: Rect,
    pub listview: Option<isize>, pub icons_visible: bool,
    pub wpe: Vec<WpeWindow>, pub we_pid: Option<u32>,
    pub target: CaptureTarget,
}
pub fn discover() -> Result<DesktopWindows, AppError>
```

Store HWNDs as `isize` so the structs are `Send`. Steps:

1. `FindWindowW("Progman", None)`. If none: `NoDesktopWindow`.
2. `EnumChildWindows(progman)`, which walks all descendants. Collect `SHELLDLL_DefView`, `SysListView32` (whose parent
   is DefView) and windows of class `WPEDesktopDX11Window` or `WPECloneView`.
3. Legacy layout (pre-24H2; **untested**): also `EnumWindows` top-level `WorkerW` and `EnumChildWindows` each one for
   WPE classes, DefView and ListView.
4. For each WPE window, record `GetWindowRect` and `GetWindowThreadProcessId`. Keep only windows whose process image
   file name is `wallpaper64.exe` or `wallpaper32.exe`.
5. `icons_visible = listview.is_some() && IsWindowVisible(listview)`.
6. Target:
   - If the WPE host (`GetAncestor(wpe, GA_PARENT)`) is a child of Progman, or there is no WPE: target = Progman.
     This is the layout proven on Windows 11 24H2 or newer.
   - If the host is a top-level `WorkerW`: target = that WorkerW. It is top-level and therefore capturable, and it
     excludes icons, so every monitor reports "clean".
   - `target.rect = GetWindowRect(target)`.

**`win/monitors.rs`**

```rust
pub struct Monitor {
    pub id: String,              // device path (QueryDisplayConfig monitorDevicePath) or GDI name fallback
    pub gdi_name: String,        // "\\.\DISPLAY1"
    pub friendly: Option<String>,// monitorFriendlyDeviceName, e.g. "Monitor-A"
    pub rect: Rect,              // physical px, virtual-desktop coords (may be negative)
    pub primary: bool,
    pub dpi: u32,                // GetDpiForMonitor MDT_EFFECTIVE_DPI
    pub index: u32,              // 1-based, sorted by (rect.x, rect.y) → "M1", "M2"
}
pub fn enumerate() -> Vec<Monitor>
```

1. `EnumDisplayMonitors` + `GetMonitorInfoW(MONITORINFOEXW)`.
2. `QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS)` → for each path:
   - `DisplayConfigGetDeviceInfo(GET_SOURCE_NAME)` gives `viewGdiDeviceName`; match it to `szDevice`;
   - `GET_TARGET_NAME` gives `monitorFriendlyDeviceName` and `monitorDevicePath`.

**`win/icons.rs`**

```rust
pub fn icon_rects(listview: isize, timeout_ms: u32) -> Result<Vec<Rect>, AppError>  // screen physical px
```

1. `CoInitializeEx(COINIT_MULTITHREADED)`, with a guard that uninitializes.
2. `CoCreateInstance(CUIAutomation8)` → `IUIAutomation2`. Set `SetConnectionTimeout(timeout_ms)` and
   `SetTransactionTimeout(timeout_ms)` (2000).
3. `ElementFromHandle(listview)` → `FindAll(TreeScope_Children, CreateTrueCondition())`.
4. For each element, read `CurrentBoundingRectangle` and skip empty rects.

The process is PerMonitorV2, so the rects are physical pixels. Each rect includes the icon label.

If UIA fails or times out, return `Ok(vec![])` and add a warning "Couldn't read desktop icon positions". Do not fail
the job.

### 8.3 `we.rs`

```rust
pub struct WeInstall { pub dir: PathBuf, pub config: PathBuf }
pub fn find_install(we_pid: Option<u32>) -> Option<WeInstall>
```

Try in order:
1. Directory of `process_image_path(we_pid)`, if it holds `config.json`.
2. `HKCU\Software\Valve\Steam\SteamPath` → `<steam>\steamapps\libraryfolders.vdf` → each library `path` →
   `<lib>\steamapps\common\wallpaper_engine\config.json`.
3. Same via `HKLM\SOFTWARE\WOW6432Node\Valve\Steam\InstallPath`.

Never hardcode the path.

```rust
pub fn parse_library_paths(vdf: &str) -> Vec<PathBuf>
```

A line-based parser. Every line matching `^\s*"path"\s+"(.*)"\s*$` gives a path. Unescape `\\` to `\`. Prefer the
library whose block contains `"431960"`, otherwise try all.

```rust
pub struct Playback { pub maximized: String, pub fullscreen: String, pub focus: String }
pub struct WeConfig {
    pub user: String,
    pub selected: BTreeMap<u32, PathBuf>,           // N from "MonitorN" → file
    pub locations: HashMap<String, u32>,            // normalized device path → monitormap[..].location
    pub playback: Playback,                          // missing → "run"
    pub fps: Option<u32>,                            // general.user.fps
}
pub fn read_config(path: &Path) -> Result<WeConfig, AppError>
```

- Read with `serde_json::Value`.
- User = the top-level keys not starting with `?` that have `general.wallpaperconfig.selectedwallpapers`. If there are
  several, prefer the one equal (case-insensitive) to `HKCU\Software\Valve\Steam\AutoLoginUser`; otherwise take the
  first.
- Normalize device paths with `to_lowercase()` and `replace('\\', "/")` on both sides.

```rust
pub struct WallpaperInfo { pub title: String, pub kind: Option<String>, pub file: String }
pub fn wallpaper_info(file: &Path) -> Option<WallpaperInfo>
```

Reads `file.parent()/project.json` (`title`, `type`). The title falls back to the folder name.

```rust
pub fn wallpaper_for(cfg: &WeConfig, mon: &Monitor, all: &[Monitor]) -> Option<WallpaperInfo>
```

1. `n = cfg.locations[normalize(mon.id)]`. Fallback: primary = 0, then the others by `index` order.
2. `cfg.selected.get(n)`. If absent and `selected.len() == 1`, use that single entry. This covers clone and span
   layouts, where only `Monitor0` exists.

The `location` mapping is a **heuristic**, verified only for the clone layout (§15).

```rust
pub fn playback_warnings(p: &Playback) -> Vec<String>
```

Produces one string for each value that is not `"run"`. Examples:
- `focus == "pause"` → "Wallpaper Engine pauses when another app is focused, including WE-Grab. Click the desktop or
  another monitor's empty area after pressing Record."
- `maximized` / `fullscreen` → "Wallpaper Engine pauses while an app is maximized/fullscreen. Restore such windows or
  the clip will freeze."

### 8.4 `crop.rs` (pure, fully unit-tested)

```rust
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }   // + intersects(), intersect(), offset(), right(), bottom()

/// Maps a monitor rect (virtual-desktop px) into the target's frame coordinates.
pub fn to_capture_space(mon: Rect, target: Rect, frame_w: u32, frame_h: u32) -> Result<Rect, AppError>
```

1. `sx = frame_w / target.w` and `sy = frame_h / target.h`. They are 1.0 when the process is DPI-aware; other values
   are tolerated with a warning log.
2. `x = round((mon.x - target.x)·sx)`, and the same for `y`, `w`, `h`.
3. Clamp to the frame, then floor `w` and `h` to even.
4. Error `DisplayChanged` if the result is empty.

```rust
pub enum IconCrop { Clean, Crop { rect: Rect, fraction: f32 }, Covered }   // rect is monitor-local; fraction = rect.w / mon.w; Covered = not even 2x2 px is free
pub fn icon_free_rect(mon_w: i32, mon_h: i32, icons_local: &[Rect], pad: i32) -> IconCrop
```

Algorithm:

1. Pad each icon by `pad = round(6·dpi/96)` and intersect it with the monitor. Drop empty ones. If none are left,
   return `Clean`.
2. `feasible(w, h)`: for each `x ∈ {0} ∪ {o.right}` and `y ∈ {0} ∪ {o.bottom}` with `x+w ≤ W` and `y+h ≤ H`, return
   the first position whose rectangle intersects no obstacle.
   - Proof: from any free placement, slide left until hitting 0 or some `o.right`, then up until hitting 0 or some
     `o.bottom`. Both moves keep it free.
   - Cost with n icons: O(n³). For n = 200 that is about 8 M checks per call.
3. Binary search the largest even `w ∈ [2, W]` with `h = even(round(w·H/W))` and `feasible`. Feasibility is monotonic.
4. Among the feasible positions for the best `w`, pick the one whose centre is nearest the monitor centre.
5. Return `Crop { rect, fraction }`. The UI warns when `fraction < 0.5`.

Unit tests:
- negative-x monitor mapping (`-2560`);
- mixed 2560×1440 + 1920×1080 with y offset;
- scale factor 1.5 mismatch;
- no icons → `Clean`;
- a column of icons on the left 120 px → crop starts at x ≥ 120 with aspect within 1 px;
- a fully covered monitor → `Covered` (a job then captures the whole monitor and warns);
- even sizes are always even.

### 8.5 `capture.rs`

The crate API, verified against the 2.0.1 sources:
- `GraphicsCaptureApiHandler` with `type Flags`, `type Error`, `fn new(ctx: Context<Flags>)`,
  `fn on_frame_arrived(&mut self, frame: &mut Frame, ctl: InternalCaptureControl)` and `fn on_closed`.
- `Handler::start_free_threaded(settings) -> Result<CaptureControl<H, H::Error>, GraphicsCaptureApiError<H::Error>>`.
- `CaptureControl::stop()` joins.
- `Settings::new(item, cursor, border, secondary, min_interval, dirty_region, color_format, flags)`.
- `Window::from_raw_hwnd(ptr)` implements `TryInto<GraphicsCaptureItemType>` and calls `CreateForWindow` without the
  `is_valid` filter, so Progman works.
- `Frame` exposes `width()`, `height()`, `as_raw_texture()`, `device()`, `device_context()` and `desc()`.
- `GraphicsCaptureApi::is_supported()`, `is_border_settings_supported()` and
  `is_minimum_update_interval_supported()`.

```rust
pub type CapErr = Box<dyn std::error::Error + Send + Sync>;

pub struct SessionOpts { pub target_hwnd: isize, pub min_interval: Option<Duration> }
fn settings<F>(o: &SessionOpts, flags: F) -> Settings<F, Window>
```

`settings` uses:
- `Window::from_raw_hwnd(o.target_hwnd as _)`;
- `CursorCaptureSettings::WithoutCursor`;
- `DrawBorderSettings::WithoutBorder`;
- `SecondaryWindowSettings::Default`;
- `MinimumUpdateIntervalSettings::Custom(d)` if `min_interval` is set and supported, else `Default`;
- `DirtyRegionSettings::Default`;
- `ColorFormat::Bgra8`.

Start errors map as follows:
- `ItemConvertFailed` → `CaptureUnsupported`.
- If `BorderConfigUnsupported` (older Windows): retry once with `DrawBorderSettings::Default`, and add the warning
  "Windows draws a yellow border around the desktop while capturing on this version".
- Anything else → `CaptureFailed` with detail.

**Readback.** Do not use `Frame::buffer_crop`: it allocates a new staging texture on every call.

```rust
struct Readback { staging: Option<ID3D11Texture2D>, w: u32, h: u32 }
impl Readback {
    /// CopySubresourceRegion(crop box) → Map(D3D11_MAP_READ) → copy w*4 bytes per row (RowPitch may be padded) → Unmap.
    fn copy(&mut self, frame: &mut Frame, crop: Rect, dst: &mut [u8]) -> windows::core::Result<()>
}
```

The staging texture is created lazily: `Usage=STAGING`, `CPUAccessFlags=READ`, `BindFlags=0`, `Format=frame.desc().Format`,
1 mip, 1 array slice, 1 sample. It is only ever used on the WGC thread.

**Pooled frames.**

```rust
pub struct PooledFrame { pub buf: Vec<u8>, pub seq: u64, pool: crossbeam_channel::Sender<Vec<u8>> }
impl Drop for PooledFrame { fn drop(&mut self) { let _ = self.pool.try_send(std::mem::take(&mut self.buf)); } }
pub type FrameRef = Arc<PooledFrame>;

pub struct Shared {                                  // Arc<Shared> is RecordHandler::Flags
    pub crop: Mutex<Option<Rect>>,                   // capture-space; set by job after first frame size known
    pub expected: Mutex<Option<(u32,u32)>>,          // frame size; mismatch → DisplayChanged
    pub latest: Mutex<Option<FrameRef>>,
    pub first_frame: (Mutex<bool>, Condvar),
    pub pool_rx: Receiver<Vec<u8>>, pub pool_tx: Sender<Vec<u8>>, pub allocated: AtomicUsize, pub pool_cap: usize,
    pub frame_bytes: AtomicUsize,
    pub seq: AtomicU64, pub dropped: AtomicU64, pub changes: AtomicU64, last_hash: AtomicU64,
    pub error: Mutex<Option<AppError>>, pub cancel: Arc<AtomicBool>,
}
pub struct RecordHandler { shared: Arc<Shared>, rb: Readback }
```

`on_frame_arrived` does, in order:

1. If cancelled or an error is set: `ctl.stop()` and return.
2. Frame size. On the first frame, store `expected = (w, h)` and notify `first_frame`, then return. The job computes
   the crop from this size and sets `crop`.
3. If the size differs from `expected`: set the error `DisplayChanged` and stop.
4. If `crop` is still `None`, return.
5. Get a buffer: `pool_rx.try_recv()`. Otherwise, if `allocated < pool_cap`, allocate `vec![0; frame_bytes]`.
   Otherwise `dropped += 1` and return.
6. `rb.copy(frame, crop, &mut buf)`.
7. Hash 1024 grid-sampled pixels with FNV-1a. If it differs from the last hash, `changes += 1`.
8. `latest = Some(Arc::new(PooledFrame{ buf, seq: seq.fetch_add(1), pool: pool_tx.clone() }))`.

### 8.6 `pacer.rs`

```rust
pub struct PaceStats { pub sent: u64, pub repeated: u64, pub late: u64 }
pub fn run_pacer(shared: &Shared, fps: u32, total: u64, tx: Sender<FrameRef>,
                 on_tick: impl FnMut(u64 /*sent*/, &PaceStats)) -> Result<PaceStats, AppError>
```

- Wait for the first `latest` (Condvar, 3 s timeout → `NoFrames`). Then `t0 = Instant::now()` and
  `period = 1/fps` (a `Duration` from nanoseconds).
- For `n in 0..total`:
  1. `due = t0 + n·period`.
  2. Sleep until `due` in ≤ 20 ms slices, checking `cancel` and `error`. Rust's `std::thread::sleep` uses a
     high-resolution waitable timer on Windows 10 1803+, accurate to about 1 ms.
  3. If `now - due > period`, `late += 1`.
  4. `f = latest.clone()`. If `f.seq` equals the previous sent seq, `repeated += 1`.
  5. Loop `tx.send_timeout(f, 50ms)` until it succeeds, a cancel or error is set, or the receiver disconnects
     (→ `FfmpegFailed`, details come from the writer).
  6. Call `on_tick` at most every 100 ms.
- Return; dropping `tx` closes the writer.

### 8.7 `job.rs`

```rust
#[derive(Deserialize)] #[serde(rename_all = "camelCase")]
pub struct JobRequest {
    pub monitor_id: String,
    pub kind: Kind,                    // "still" | "clip"
    pub format: Format,                // "png"|"jpg"|"webp"|"webm"|"mp4"|"gif"|"mkv"
    pub quality: u8,                   // jpg/webp quality, or crf for mp4/webm, or gif colors/… see below
    pub webp_lossless: bool,
    pub gif_colors: u16, pub gif_dither: Dither,
    pub duration_s: f32,               // clip only, 1..=60
    pub fps: u32,                      // 24|30|60, gif: 10|20|25|50
    pub scale: Scale,                  // {"mode":"native"} | {"mode":"height","value":1080} | {"mode":"width","value":1280}
    pub loop_fade_s: Option<f32>,
    pub crop_icons: bool,
    pub out_dir: String,
}
```

`quality` means: JPG/WebP quality, MP4 CRF, or WebM CRF. Validation rejects anything outside the ranges in §7 with
`Invalid`. It also rejects a non-GIF fps outside {24, 30, 60} and a GIF fps outside {10, 20, 25, 50}.

```rust
#[derive(Serialize, Clone)] #[serde(tag = "type", rename_all = "camelCase")]
pub enum JobEvent {
    Progress { phase: Phase, elapsed_ms: u64, frames: u64, frames_total: u64, percent: f32, repeated: u64, late: u64, dropped: u64 },
    Done { path: String, bytes: u64, width: u32, height: u32, frames: u64, warnings: Vec<String> },
    Failed { error: AppError },
    Cancelled,
}
pub enum Phase { Preparing, Capturing, Encoding, Finalizing }   // serialize camelCase

pub struct JobEnv { pub ffmpeg: PathBuf, pub temp_root: PathBuf }   // temp_root = %TEMP%\we-grab
pub struct JobHandle { pub cancel: Arc<AtomicBool>, pub thread: JoinHandle<()>, child: Arc<Mutex<Option<Child>>> }
pub fn spawn(req: JobRequest, env: JobEnv, sink: impl Fn(JobEvent) + Send + 'static) -> JobHandle
pub fn run_blocking(req: &JobRequest, env: &JobEnv, cancel: &Arc<AtomicBool>, child: &Arc<Mutex<Option<Child>>>,
                    sink: &dyn Fn(JobEvent)) -> Result<JobDone, AppError>   // used by spawn and by tests
impl JobHandle { pub fn cancel(&self) /* set flag + kill child */; pub fn join(self) }
```

`job.rs` must not depend on Tauri, so tests can drive it.

**`run_blocking` flow**

1. **Preparing**
   1. `desktop::discover()`. If there are no WPE windows: `WeNotRunning`.
   2. `monitors::enumerate()`. Find `monitor_id`; otherwise use the primary and add a warning.
   3. Read WE config and playback warnings.
   4. If `crop_icons` and the target is Progman and icons are visible: run `icon_rects`, convert to monitor-local
      coordinates, then `icon_free_rect`.
   5. Compute `crop_local`: the whole monitor, or the icon-free rect.
   6. Compute `N = round(D·fps)` and `K`. A still uses N = 1 and K = 0.
   7. Output size (§7.4).
   8. Paths (`naming.rs`) and `tmp = temp_root\job-<timestamp>-<pid>`, created.
   9. **Disk preflight.** Temp needs `W·H·(N+K)·0.5`. The output needs MKV `w·h·N·1.5`, GIF `w·h·N·0.3`, others
      `w·h·N·0.05`, stills `w·h·4`. Add a 512 MB margin. If either drive (they can be the same) is short:
      `DiskFull` with numbers.
2. **Start the capture session** with `min_interval = period/2`, when supported, on the target HWND. Wait for the first
   frame (3 s → `NoFrames`). Read `expected`, compute `crop = to_capture_space(mon.rect + crop_local offset, target.rect,
   frame_w, frame_h)`, then set `shared.crop` and `frame_bytes = crop.w·crop.h·4`. Pool cap `K` as in §2.
3. **Still**
   1. Wait for a `latest` frame with `seq ≥ 1` (taken ≥ 1 frame after crop set), up to 1 s. Otherwise use the newest.
   2. Stop the capture.
   3. Spawn ffmpeg (§7.1) with the stdin frame, write it, close stdin, wait.
   4. Parse the exit code and stderr.
4. **Clip stage 1** (phase Capturing)
   1. Spawn ffmpeg (§7.2) and assign it to the Job Object.
   2. Start the writer thread: `for f in rx { stdin.write_all(&f.buf)? }`. Every 1 s, check
      `free_bytes(tmp) < 256 MB` → `DiskFull`.
   3. Run `run_pacer(total = N+K)` on the job thread, emitting progress
      `percent = sent/(N+K)·(clips: 70 %)`.
   4. Stop the capture, join the writer, `wait()` ffmpeg. A non-zero exit gives `classify_stderr`.
   5. Warnings:
      - `changes == 0` → "The wallpaper didn't change during the recording. Is it paused?"
      - `late/(N+K) > 2 %` → "{p}% of frames were repeated because encoding couldn't keep up. Try 30 fps or a smaller
        monitor."
5. **Clip stage 2** (phase Encoding)
   1. Spawn ffmpeg (§7.3/§7.4) to `<final>.partial.<ext>`. It reads `-progress`, and
      `percent = 70 + 30·frame/N` (GIF splits its share 40/60 across passes A and B).
   2. Phase Finalizing: rename `.partial` to the final name; if that is taken, `naming::unique` again.
   3. Delete `tmp`.
6. **Cancel or error at any point.** Set `cancel`, `child.kill()`, stop the capture, join the threads, then delete
   `tmp` and any `.partial`. Emit `Cancelled` or `Failed`.

**Concurrency.** `AppState.job: Mutex<Option<JobHandle>>`. `start_job` returns `Busy` if a running job's thread is
not finished.

### 8.8 `preview.rs`

```rust
pub struct PreviewHandle { control: CaptureControl<PreviewHandler, CapErr> }
pub struct PreviewFlags { pub app: tauri::AppHandle, pub monitors: Vec<(String /*id*/, Rect /*capture-space*/)>, pub max_w: u32, pub interval: Duration }
pub fn start(target: &CaptureTarget, flags: PreviewFlags) -> Result<PreviewHandle, AppError>
pub fn stop(h: PreviewHandle)
```

- Session `min_interval = 250 ms` (4 fps). The handler also skips any frame less than 240 ms after the last one it
  handled, which covers Windows builds without `MinUpdateInterval`.
- Readback: a full-frame staging texture, the same `Readback` with crop = the whole frame. Map it and downscale
  straight from the mapped memory, with no full copy.
  - For each monitor: integer box filter with factor `f = ceil(mon.w / max_w)` (max_w 384), converting BGR to RGB.
  - Encode with `image::codecs::jpeg::JpegEncoder::new_with_quality(q=75)`.
  - Emit `preview-frame` `{ monitorId, dataUrl: "data:image/jpeg;base64,…", width, height, changed }`.
  - `changed` = the sample hash differs from that monitor's previous one.
- If the frame size differs from the size at start: emit `desktop-changed` and stop (`ctl.stop()`).
- Expected cost: about 2 × (2560×1440) box reads every 250 ms. Target **≤ 3 % total CPU** on the development machine (§12).

### 8.9 `settings.rs` and `naming.rs`

```rust
#[derive(Serialize, Deserialize, Clone)] #[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub out_dir: Option<String>,        // None → <Videos>\WE-Grab (app.path().video_dir())
    pub monitor_id: Option<String>,
    pub kind: Kind,                     // Clip
    pub still_format: Format,           // Png
    pub clip_format: Format,            // Mp4
    pub jpg_quality: u8,                // 92
    pub webp_quality: u8,               // 90
    pub webp_lossless: bool,            // false
    pub mp4_crf: u8,                    // 18
    pub webm_crf: u8,                   // 28
    pub gif_colors: u16,                // 256
    pub gif_dither: Dither,             // Sierra
    pub gif_fps: u32,                   // 20
    pub duration_s: f32,                // 10
    pub fps: u32,                       // 30
    pub scale: Scale,                   // Native
    pub custom_width: u32,              // 1280
    pub loop_enabled: bool,             // false
    pub fade_s: f32,                    // 1.0
    pub crop_icons: bool,               // true
    pub open_when_done: bool,           // true
    pub live_preview: bool,             // true
}
pub fn load(app: &AppHandle) -> Settings          // app_config_dir()/settings.json; missing/corrupt → default
pub fn save(app: &AppHandle, s: &Settings) -> Result<(), AppError>   // write settings.json.tmp then rename
```

```rust
pub fn sanitize(title: &str) -> String
```

1. Replace `<>:"/\|?*`, control characters and whitespace runs with `-`.
2. Collapse repeated `-` or `_`, then trim `-`, `.` and spaces at both ends.
3. Truncate to 80 chars on a char boundary.
4. If the result is empty, use `wallpaper`.

Reserved device names (`CON`, `NUL`, …) need no rule: the title is only ever one part of `{title}_M{n}_{ts}`.

```rust
pub fn file_stem(title: &str, monitor_index: u32, ts: &str) -> String   // "{title}_M{index}_{ts}"
pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf            // stem.ext, stem-2.ext, stem-3.ext …
```

Example: `Miku-Monitoring_M2_20261201-142233.mp4`.

### 8.10 `commands.rs` and `lib.rs`

```rust
pub struct AppState {
    pub preview: Mutex<Option<PreviewHandle>>,
    pub job: Mutex<Option<JobHandle>>,
    pub ffmpeg: Mutex<Option<Result<(PathBuf, String), AppError>>>,  // located + version, cached
}

#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct MonitorView {
    pub id: String, pub index: u32, pub label: String,       // "M1 · Monitor-A"
    pub rect: Rect, pub primary: bool, pub dpi: u32,
    pub we_active: bool,                                      // a WPE window intersects it
    pub wallpaper: Option<WallpaperInfo>,
    pub icon_crop: IconCropView,                              // {state:"clean"} | {state:"crop", rect, fraction} | {state:"unknown"}
}
#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub monitors: Vec<MonitorView>, pub virtual_rect: Rect,
    pub we_running: bool, pub warnings: Vec<String>,          // playback warnings, UIA failure, legacy target
    pub capture_supported: bool, pub ffmpeg: Option<String>,  // version line or None
    pub ffmpeg_error: Option<AppError>, pub we_fps: Option<u32>,
}
```

All commands are `async` and run blocking work in `tauri::async_runtime::spawn_blocking`. Sync Tauri commands run on
the main thread and would freeze the window.

```rust
#[tauri::command] pub async fn get_desktop(state: State<'_, AppState>) -> Result<DesktopState, AppError>
#[tauri::command] pub async fn preview_start(app: AppHandle, state: State<'_, AppState>, max_width: u32) -> Result<(), AppError> // idempotent; Busy-safe: no-op while a job runs
#[tauri::command] pub async fn preview_stop(state: State<'_, AppState>) -> Result<(), AppError>
#[tauri::command] pub async fn start_job(app: AppHandle, state: State<'_, AppState>, req: JobRequest) -> Result<(), AppError>
                  // stops preview, spawns job with sink = |e| app.emit("job", e)
#[tauri::command] pub async fn cancel_job(state: State<'_, AppState>) -> Result<(), AppError>
#[tauri::command] pub async fn get_settings(app: AppHandle) -> Result<Settings, AppError>   // fills out_dir default
#[tauri::command] pub async fn save_settings(app: AppHandle, settings: Settings) -> Result<(), AppError>
#[tauri::command] pub async fn reveal() -> Result<(), AppError>                  // the last finished output file
#[tauri::command] pub async fn open_dir() -> Result<(), AppError>                        // the saved out_dir; create_dir_all first
#[tauri::command] pub async fn open_licenses(app: AppHandle) -> Result<(), AppError>       // resource_dir()/licenses
```

`lib.rs::run()` does the following:
1. `win::ensure_dpi_aware()`.
2. Delete `%TEMP%\we-grab\job-*`, which only exist after a crash; single-instance guarantees no live job.
3. Builder:
   - `.plugin(tauri_plugin_single_instance::init(...show_main))` in release only, as in the reference app;
   - `.plugin(tauri_plugin_dialog::init())`;
   - `.manage(AppState::default())`;
   - `.setup(show_main)`;
   - `.invoke_handler(generate_handler![...])`.
4. `.build(ctx)?.run(|app, ev| if let RunEvent::ExitRequested{..} = ev { cancel job + join (≤2 s), stop preview })`.

`main.rs`:

```rust
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() { we_grab_lib::run() }
```

---

## 9. Data flow for one MP4 loop clip (2560×1440, 10 s, 30 fps, fade 1 s)

1. The UI calls `start_job`. Rust stops the preview, and the job thread starts.
2. Preparing:
   - N = 300, K = 30, so 330 frames are recorded.
   - The crop is the monitor, or the icon-free rect.
   - Temp estimate: 2560·1440·330·0.5 ≈ 0.61 GB, plus a 0.5 GB margin, checked against `%TEMP%` free space.
3. WGC on Progman at `MinUpdateInterval` 16 ms. Each WE frame is cropped on the GPU, mapped (14.7 MB) and stored as
   `latest`.
4. The pacer sends 330 frames at 33.33 ms ticks. The writer pipes them to `libx264rgb`, which writes
   `capture.mkv` (about 11 s).
5. Stage 2: two inputs, trim and `xfade` (offset 9.0 s, duration 1.0 s), `POST_YUV`, libx264 CRF 18. The result is
   300 frames written to `…partial.mp4`. The job renames it and emits `Done`.
6. The UI shows a toast "Saved Miku-Monitoring_M1_….mp4 · 38 MB" with a **Show in folder** action. If
   `openWhenDone` is set, it calls `reveal`. Then it restarts the preview if the window is visible.

---

## 10. Frontend

### 10.1 `api.ts`

```ts
export interface Rect { x: number; y: number; w: number; h: number }
export type IconCrop = { state: "clean" } | { state: "unknown" } | { state: "crop"; rect: Rect; fraction: number };
export interface WallpaperInfo { title: string; kind: string | null; file: string }
export interface MonitorView { id: string; index: number; label: string; rect: Rect; primary: boolean; dpi: number;
  weActive: boolean; wallpaper: WallpaperInfo | null; iconCrop: IconCrop }
export interface AppError { kind: string; message: string; detail: string | null }
export interface DesktopState { monitors: MonitorView[]; virtualRect: Rect; weRunning: boolean; warnings: string[];
  captureSupported: boolean; ffmpeg: string | null; ffmpegError: AppError | null; weFps: number | null }
export type Kind = "still" | "clip";
export type Format = "png" | "jpg" | "webp" | "webm" | "mp4" | "gif" | "mkv";
export type Dither = "sierra" | "bayer" | "none";
export type Scale = { mode: "native" } | { mode: "height"; value: 1080 | 720 } | { mode: "width"; value: number };
export interface Settings { outDir: string | null; monitorId: string | null; kind: Kind; stillFormat: Format; clipFormat: Format;
  jpgQuality: number; webpQuality: number; webpLossless: boolean; mp4Crf: number; webmCrf: number; gifColors: number;
  gifDither: Dither; gifFps: number; durationS: number; fps: number; scale: Scale; customWidth: number;
  loopEnabled: boolean; fadeS: number; cropIcons: boolean; openWhenDone: boolean; livePreview: boolean }
export interface JobRequest { monitorId: string; kind: Kind; format: Format; quality: number; webpLossless: boolean;
  gifColors: number; gifDither: Dither; durationS: number; fps: number; scale: Scale; loopFadeS: number | null;
  cropIcons: boolean; outDir: string }
export type Phase = "preparing" | "capturing" | "encoding" | "finalizing";
export type JobEvent =
  | { type: "progress"; phase: Phase; elapsedMs: number; frames: number; framesTotal: number; percent: number; repeated: number; late: number; dropped: number }
  | { type: "done"; path: string; bytes: number; width: number; height: number; frames: number; warnings: string[] }
  | { type: "failed"; error: AppError }
  | { type: "cancelled" };
export interface PreviewFrame { monitorId: string; dataUrl: string; width: number; height: number; changed: boolean }

export const api = {
  getDesktop: () => invoke<DesktopState>("get_desktop"),
  previewStart: (maxWidth: number) => invoke<void>("preview_start", { maxWidth }),
  previewStop: () => invoke<void>("preview_stop"),
  startJob: (req: JobRequest) => invoke<void>("start_job", { req }),
  cancelJob: () => invoke<void>("cancel_job"),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  reveal: () => invoke<void>("reveal"),
  openDir: () => invoke<void>("open_dir"),
  openLicenses: () => invoke<void>("open_licenses"),
  onPreview: (cb: (f: PreviewFrame) => void) => listen<PreviewFrame>("preview-frame", (e) => cb(e.payload)),
  onDesktopChanged: (cb: () => void) => listen("desktop-changed", () => cb()),
  onJob: (cb: (e: JobEvent) => void) => listen<JobEvent>("job", (e) => cb(e.payload)),
};
```

Errors from `invoke` arrive as the serialized `AppError` object. `fail()` reads `.message`, or uses `String(e)` for
non-objects.

### 10.2 `store.ts` (zustand, reference-app pattern)

State:
- `settings: Settings | null`, `desktop: DesktopState | null`;
- `thumbs: Record<string, string>`, `stale: Record<string, number>` (ms since the last `changed=true`);
- `job: Extract<JobEvent, {type:"progress"}> | null`, `running: boolean`;
- `warnings: string[]` (post-job), `error: AppError | null`;
- `notice: { text: string; action?: { label: string; run: () => void } } | null`, `noticeSeq: number`;
- `aboutOpen: boolean`.

Actions:
- `init()`, `refreshDesktop()`;
- `update(patch: Partial<Settings>)`: sets state, debounced `saveSettings` after 300 ms;
- `selectMonitor(id)`, `browseFolder()`, `openFolder()`;
- `start()`, `cancel()`;
- `setPreviewActive(on: boolean)`;
- `dismissError()`, `dismissNotice()`, `dismissWarnings()`, `setAbout(open)`.

Rules:
- `init`:
  1. Subscribe to `onPreview`, `onDesktopChanged` (→ `refreshDesktop`) and `onJob`.
  2. `getSettings`, then `refreshDesktop`.
  3. If `monitorId` is unknown, select the primary.
  4. Start the preview if visible and `livePreview`.
  5. Register `document.visibilitychange` and `getCurrentWindow().onResized` (→ `isMinimized()`). Hidden or
     minimized → `previewStop`; visible → `previewStart(384)`.
  6. `window.focus` → `refreshDesktop` (throttled to once per 2 s).
- `start()`:
  1. Build `JobRequest` from settings: format by kind, quality by format, fps = gif ? `gifFps` : `fps`,
     `loopFadeS = kind==="clip" && loopEnabled ? fadeS : null`, scale with `customWidth`.
  2. `running = true`, then `api.startJob`.
- `onJob`:
  - progress → `job`.
  - done:
    1. `running=false`, `job=null`.
    2. `warnings = e.warnings`.
    3. `say("Saved <file name> · <size>", {label:"Show in folder", run: () => api.reveal()})`.
    4. If `openWhenDone`, `api.reveal()`.
    5. Restart the preview.
  - failed → `error`, then restart the preview.
  - cancelled → `say("Cancelled")`, then restart the preview.
- `browseFolder()`: `open({ directory: true, defaultPath: settings.outDir })` from `@tauri-apps/plugin-dialog`. If
  it returns a string, `update({ outDir })`.

### 10.3 `format.ts` (pure)

- `FORMATS: Record<Format, { label; kind: Kind; ext; quality?: { key: keyof Settings; min; max; step; label; hint } }>`.
  Labels: `PNG (lossless)`, `JPG`, `WebP`, `MP4 (H.264)`, `WebM (VP9)`, `GIF`, `MKV (lossless FFV1)`.
- `outputSize(src: {w,h}, scale, customWidth) → {w,h}`, the same rules as §7.4.
- `estimate(settings, mon, crop) → { w, h, frames, tempGB, outHint }`. The footer line reads, for example:
  `2560×1440 · 30 fps · 300 frames · temp ≈ 0.6 GB`.

### 10.4 Components

**TitleBar** (adapted from the reference app):
- `.brand`: dot (`live` while `running`), name **WE-Grab**, status `Idle` / `Capturing` / `Encoding` / `Saving`
  (uppercase `.status`, `.live-text` while running).
- `.actions`:
  - the **Settings** popover (`w320`) with two `Setting` rows, "Live preview" (`livePreview`) and "Open folder when
    done" (`openWhenDone`), then a `.pm-sep` and a `.pm-item` "About & licenses…" (→ `setAbout(true)`);
  - the primary button. While idle it reads `Capture` (still) or `Record {D} s` (clip) with `className="primary"`.
    It is disabled when there is no desktop, no ffmpeg, no monitor, `!weRunning` or `!captureSupported`.
  - While running, the button reads `Cancel` with `className="danger"`.
- `.wc`: verbatim.

**MonitorPicker**: `section.panel`, heading `span.label` "Monitor" and a ghost **Refresh** button with `Icon reset`.
- Container `.monitors`, `position: relative`, `width: 100%`. Height = container width × `virtualRect.h/virtualRect.w`,
  capped at 280 px; the width shrinks to keep the aspect.
- Each monitor is a `button.mon` placed with percentage `left/top/width/height` from its rect relative to
  `virtualRect`, with a 6 px inset gap. Content:
  - `img` (thumb, `object-fit: cover`), or a placeholder while there is none;
  - overlay bottom-left `M{index}` and `{w}×{h}`, plus a `★` badge for the primary;
  - top-right `.badge`: `Icons` (warn colour) if `iconCrop.state==="crop"`, `No WE` if `!weActive`, `Paused?` if
    `stale > 3000`.
  - When `cropIcons` and state crop, a dashed `.crop` rect is positioned from `iconCrop.rect / mon.rect`.
- Selected: `aria-pressed="true"`, accent border and `--glow`.
- Below: one line for the selected monitor:
  `{wallpaper.title} · {kind}` + ` · {n} icons → crop {w}×{h} ({pct}%)` or ` · no desktop icons`.
- While running: tiles are disabled, and the selected tile shows the overlay text `Recording…`.

**OutputPanel**: `section.panel` containing `.params` (grid, reused from the reference app):
1. `Segmented` Still | Clip (`kind`).
2. `Select` Format, with options filtered by kind.
3. The quality control for the format: `Slider` (JPG/WebP quality, CRF), the WebP "Lossless" switch, GIF colours
   `Slider` and GIF dither `Select`. Nothing for PNG or MKV.
4. Clip only:
   - `Slider` Duration 1–60 s.
   - `Select` FPS: `24/30/60`, or `10/20/25/50` for GIF. Hint "Wallpaper Engine renders at {weFps} fps".
   - `Select` Size: `Native`, `1080p`, `720p`, `Custom width…`. Custom shows a number input with step 2.
   - A loop row: `switch` "Seamless loop" plus a `Slider` "Crossfade" `0.2–min(3, D/2)` s, disabled when off.
5. `switch` "Crop out desktop icons". Hint: "Keeps the largest icon-free area at the monitor's shape" or "This monitor
   has no desktop icons".
6. `FolderField`: a read-only `input` with the path, ghost buttons **Browse…** and **Open** (`Icon folder`).
7. `small.estimate`: the line from `estimate()`. A GIF warning appears in `--warn` when `w > 960`.

All controls are disabled while running. Double-clicking a slider resets it to the default (reference-app pattern).

**Slider**: `({label, value, min, max, step, unit, format?, onChange, def})` renders a `<label><span>{label}<b>{v}</b></span><input type=range style={{"--p": pct}}/></label>`.
Extract the markup from `FilterCard.tsx`.

**Segmented**: a `div.seg` of `button`s with `aria-pressed`. The pressed one uses `.toggled` styling.

**JobFooter**: in `footer.footer`. While running it shows `span.label` with the phase, `small` with
`{elapsed s} · frame {frames}/{framesTotal}{late>0 ? " · {late} late" : ""}`, and `.progress > div` at width
`percent%`; `indeterminate` while preparing. While idle it shows `small` with the estimate. `<Toast/>` stays here, as
in the reference app.

**Banners** in `App.tsx`, above the panels, reusing `.banner.error` and `.banner.warn`:
- `ffmpegError` (error);
- `!weRunning` (warn, with a Refresh button);
- `!captureSupported` (error);
- `desktop.warnings` (warn, one each);
- the post-job `warnings` (warn, dismissable);
- `error` (error; clicking dismisses it; a `details` element shows `error.detail` in a `pre`).

**AboutModal**: reuses `.backdrop` and `.modal`. It shows the app name and version, the credit text from §6.1,
buttons **Open license files** (`openLicenses`) and **Close**, and closes on Escape (NvidiaPrompt pattern).

**Icon.tsx** additions to `PATHS`:

```ts
folder: "M2 4.5h4l1.5 1.5H14v6.5H2z",
monitor: "M2 3.5h12v8H2zM6 14h4M8 11.5V14",
record: "M8 4.5a3.5 3.5 0 110 7 3.5 3.5 0 010-7z",
camera: "M2.5 5h2.5l1-1.5h4l1 1.5h2.5v7.5h-11zM8 6.5a2.5 2.5 0 110 5 2.5 2.5 0 010-5z",
info: "M8 7.5V11M8 5v.01M8 1.5a6.5 6.5 0 110 13 6.5 6.5 0 010-13z",
```

**Toast.tsx**: same markup. Replace the undo button with `{notice.action && <button className="toast-undo" onClick={notice.action.run}>{notice.action.label}</button>}`.

### 10.5 CSS additions to `styles.css`

```css
.panel-head { display: flex; align-items: center; justify-content: space-between; margin-bottom: 12px; }
.monitors { position: relative; width: 100%; max-height: 280px; margin: 0 auto; }
.mon { position: absolute; padding: 0; overflow: hidden; background: rgba(255,255,255,0.03); border: 1px solid var(--line-strong); border-radius: var(--r); }
.mon img { width: 100%; height: 100%; object-fit: cover; display: block; }
.mon[aria-pressed="true"] { border-color: var(--accent); box-shadow: var(--glow); }
.mon .mon-tag { position: absolute; left: 6px; bottom: 6px; padding: 1px 6px; font-size: 11px; background: rgba(9,11,14,0.72); border-radius: 2px; }
.mon .badge { position: absolute; right: 6px; top: 6px; padding: 1px 6px; font-size: 10px; font-weight: 600; letter-spacing: .1em; text-transform: uppercase; color: var(--warn); background: rgba(9,11,14,0.72); border-radius: 2px; }
.mon .crop { position: absolute; border: 1px dashed var(--accent); pointer-events: none; }
.mon .busy { position: absolute; inset: 0; display: grid; place-items: center; background: rgba(0,0,0,0.45); color: var(--accent); font-weight: 600; }
.mon-info { margin-top: 10px; color: var(--dim); }
.seg { display: inline-flex; gap: 0; }
.seg button { border-radius: 0; }
.seg button:first-child { border-radius: var(--r) 0 0 var(--r); }
.seg button:last-child { border-radius: 0 var(--r) var(--r) 0; margin-left: -1px; }
.seg button[aria-pressed="true"] { color: var(--accent); border-color: rgba(46,230,214,.55); background: var(--accent-soft); box-shadow: var(--glow-soft); position: relative; z-index: 1; }
.folder { display: grid; grid-template-columns: 1fr auto auto; gap: 8px; grid-column: 1 / -1; }
.folder input { min-width: 0; color: var(--dim); }
.estimate { grid-column: 1 / -1; color: var(--dim); font-variant-numeric: tabular-nums; }
.estimate .warn { color: var(--warn); }
.footer .job { display: grid; grid-template-columns: auto 1fr; gap: 6px 12px; align-items: center; }
```

### 10.6 Layout

```
┌───────────────────────────────────────────────────────────────────────────┐
│ ● WE-Grab  IDLE                           [Settings] [Record 10 s]  ─ □ ✕ │  .titlebar
├───────────────────────────────────────────────────────────────────────────┤
│ .banner.warn  Wallpaper Engine pauses when another app is focused …       │
│ ┌ MONITOR ─────────────────────────────────────────────── [↻ Refresh] ┐  │
│ │   ┌───────────────────┐┌───────────────────┐  (tiles mirror Windows'│  │
│ │   │  live thumbnail   ││  live thumbnail   │   display arrangement)  │  │
│ │   │ M1 2560×1440      ││ M2 2560×1440 ★    │  ICONS badge, dashed    │  │
│ │   └───────────────────┘└───────────────────┘  crop rectangle         │  │
│ │ Miku Monitoring · scene · 7 icons → crop 2240×1260 (88%)            │  │
│ └──────────────────────────────────────────────────────────────────────┘  │
│ ┌ OUTPUT ──────────────────────────────────────────────────────────────┐  │
│ │ [Still|Clip]   Format [MP4 (H.264) ▾]   Quality (CRF) ────●── 18     │  │
│ │ Duration ──●── 10 s   FPS [30 ▾]   Size [Native ▾]                   │  │
│ │ Seamless loop [▭]   Crossfade ──●── 1.0 s                            │  │
│ │ Crop out desktop icons [▭]  Keeps the largest icon-free area …       │  │
│ │ Folder [C:\Users\…\Videos\WE-Grab              ] [Browse…] [Open]    │  │
│ └──────────────────────────────────────────────────────────────────────┘  │
├───────────────────────────────────────────────────────────────────────────┤
│ CAPTURING  4.2 s · frame 126/330            ██████████░░░░░░░░░░░  (toast)│  .footer
└───────────────────────────────────────────────────────────────────────────┘
```

---

## 11. Edge cases

| Case | Handling |
|---|---|
| WE not running (no WPE windows) | `get_desktop.weRunning=false` → warn banner and Record disabled. `start_job` → `WeNotRunning`. |
| WE running but a monitor shows no WE window | `weActive=false` → "No WE" badge. Capture is allowed: it records the Windows wallpaper. |
| WE playback set to pause or stop | Warn banner from `playback_warnings`. After the job, the warning "wallpaper didn't change" appears if `changes==0`. In the preview, the "Paused?" badge appears after 3 s without change. |
| Progman missing or WGC refused | `NoDesktopWindow` / `CaptureUnsupported`. `capture_supported = GraphicsCaptureApi::is_supported()` at startup. |
| Legacy desktop tree (WorkerW top-level) | Target that WorkerW. Icons are excluded; this path is untested and shows a warning "legacy desktop layout". |
| Negative coordinates, mixed resolutions, gaps in the virtual desktop | `to_capture_space` subtracts `target.rect` origin. Gaps are never cropped. |
| Mixed DPI | PerMonitorV2, so everything is physical pixels. A scale mismatch is detected from frame size versus rect and corrected (§8.4). |
| Display change during preview or job | Frame size changes → preview emits `desktop-changed`, and the job fails with `DisplayChanged`. |
| Screen locked, off or asleep | No first frame within 3 s → `NoFrames`. During a recording, the pacer repeats the last frame. That counts toward the "didn't change" warning. |
| Odd sizes | Crops and scaled sizes are always even. |
| Desktop icons hidden | `icons_visible=false` → every monitor is `clean`. |
| Icons cover most of a monitor | `fraction < 0.5` → hint in warn colour: "Icons cover much of this monitor; crop keeps {pct}% width". |
| UIA hangs or fails | 2 s timeout → `unknown` state, crop off, warning. |
| ffmpeg missing | `ffmpegError` banner and Record disabled. Simulate with env `WEGRAB_FFMPEG=C:\nope.exe`. |
| ffmpeg crashes mid-stage | Writer gets `BrokenPipe` → job reads the stderr tail → `FfmpegFailed` or `DiskFull`. |
| Disk full | Preflight estimate, a 1 s free-space poll in stage 1, and stderr classification. |
| Encoder too slow | Repeated frames are counted as `late`; warning above 2 %. |
| Output folder missing or not writable | `create_dir_all`, else `Io` with the path. |
| Name collision | `naming::unique` at start and again at rename. |
| Second Record press | `Busy`. The UI already disables the button. |
| App closed during job | `ExitRequested` → cancel, kill ffmpeg, delete temp and partial. The Job Object kills ffmpeg even on a crash. |
| Stale temp after crash | Deleted at startup. |
| Window hidden or minimized | Preview stops. CPU ≈ 0. |
| Title with emoji or odd characters | `sanitize`. |
| WE config unreadable | Titles become `null` → file name uses `wallpaper`. Capture still works. |

---

## 12. Verification plan (the dev runs it, nothing manual)

These tests only *read* the screen. They never press keys, move windows, minimize, or touch WE. That keeps them within
the brief's "no disturbance" rule.

### 12.1 Unit tests (`cargo test` in `src-tauri`)

- `crop.rs`: the cases in §8.4.
- `ffmpeg.rs`:
  - golden-string tests of every arg builder: each row of §7, the loop graph for n=300/k=30/fps=30 (expects
    `offset=9.000000`), and the GIF `pi` index for loop and no-loop;
  - `parse_progress_line` on a captured sample;
  - `classify_stderr("No space left on device")` returns `DiskFull`.
- `job.rs` (pure helpers): output-size rules (never upscale, even), `N`/`K` math, disk estimate.
- `naming.rs`: `sanitize` on `"Miku: Monitoring?"`, `"   "`, an 120-char emoji title; `unique` collisions in
  a temp dir.
- `we.rs`: `tests/fixtures/we_config.json` returns user, `selected[0]`, `locations` (two device paths → 0 and 1),
  playback `run`, fps 60. `libraryfolders.vdf` returns the paths. `wallpaper_for` falls back to the single entry.
- `settings.rs`: `{}` deserializes to the defaults; unknown fields are ignored.

### 12.2 Live tests (`cargo test --test live -- --ignored --test-threads=1 --nocapture`)

`tests/live.rs`. Each test starts with `we_grab_lib::win::ensure_dpi_aware()`.

1. **`layout`** prints the monitors, the Progman rect, the WPE windows, the target and the WE titles. With
   `WEGRAB_EXPECT_MONITORS=2` on a two-monitor setup it asserts:
   - two monitors, `(-2560,0,2560,1440)` and `(0,0,2560,1440)`;
   - the Progman rect is 5120×1440;
   - at least one WPE window, and the target is Progman;
   - the wallpaper title is non-empty.
2. **`icons`** prints the icon count and rects per monitor and the `icon_free_rect` result. It asserts that rects lie
   inside some monitor.
3. **`capture_1s_each_monitor`**. For each monitor, run session + pacer, without ffmpeg, at 30 fps for 30 frames into
   a collecting channel. Assert:
   - exactly 30 frames;
   - each buffer length is `mon.w·mon.h·4`;
   - mean luma over a 64×36 sample grid is above 4 (not black);
   - at least 2 distinct frame hashes, when `WEGRAB_EXPECT_ANIMATION=1` is set; otherwise only print it;
   - `GetForegroundWindow()` is unchanged before and after (no focus steal);
   - WE `config.json` modified time and length are unchanged (no WE setting changes).
4. **`formats`**. On the primary monitor, `run_blocking` into a temp out dir with `WEGRAB_FFMPEG` from the manifest
   dir. Jobs:
   - stills: png, jpg, webp lossy, webp lossless;
   - 2 s clips at 30 fps: mp4, webm, mkv;
   - gif at 20 fps with 720p scale;
   - mp4 with a 0.5 s loop fade at 720p;
   - a still with `crop_icons`.

   For each output, `tools\ffprobe.exe -v error -count_frames -select_streams v:0 -show_entries
   stream=codec_name,width,height,pix_fmt,nb_read_frames -of json` must give:

   | Output | codec_name | pix_fmt | nb_read_frames |
   |---|---|---|---|
   | png | `png` | `rgb24` | 1 |
   | jpg | `mjpeg` | `yuvj444p` or `yuv444p` | 1 |
   | webp | `webp` | — | 1 |
   | mp4 | `h264` | `yuv420p` | 60 |
   | webm | `vp9` | `yuv420p` | 60 |
   | mkv | `ffv1` | `bgr0` or `gbrp` | 60 |
   | gif | `gif` | — | 40 |

   - Width and height equal the monitor size, the 720p rule, or the icon crop.
   - The test also asserts that the temp dir is removed afterwards and that no `.partial` files are left.
5. **`loop_seam`**. Decode the looped MP4 with `ffmpeg -i out.mp4 -f rawvideo -pix_fmt rgb24 pipe:1`, streaming.
   Compute PSNR(frame0, frame1) and PSNR(last, frame0). Assert `seam ≥ adjacent − 3 dB`, matching the experiment.
   Skip the assert unless `WEGRAB_EXPECT_ANIMATION=1`; identical frames give infinite PSNR.
6. **`cancel`**. Start a 10 s mp4 job, cancel after 1.5 s. Assert a `Cancelled` event, no ffmpeg process left (check
   the child handle), and no temp or partial files.
7. **`ffmpeg_missing`**. With `WEGRAB_FFMPEG=C:\nope.exe`, `ffmpeg::locate()` returns `FfmpegMissing`.

### 12.3 `scripts/verify.ps1`

Runs, stopping on the first failure:
1. `npm run fetch-ffmpeg`
2. `npm run build`, which includes the `tsc` type check
3. `cargo test --manifest-path src-tauri/Cargo.toml`
4. `cargo test --manifest-path src-tauri/Cargo.toml --test live -- --ignored --test-threads=1 --nocapture`
5. `cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`

### 12.4 Performance checks (manual, scripted with PowerShell)

- **Preview CPU.** Run `npm run tauri dev` and wait 10 s. Sample `(Get-Process we-grab).CPU` and the WebView2 child
  processes over 10 s. Target ≤ 3 % of total CPU with the preview on, and about 0 % while minimized; the preview is
  confirmed stopped in the log.
- **Stage 1 at 1440p60** for 10 s: `late` ≤ 2 %. If not, apply the fallback in §15 risk 3.

### 12.5 Manual acceptance (after the build; the only manual step)

While recording, the desktop shows no yellow border, no flicker, no moved icons and no focus change. WE settings stay
unchanged.

---

## 13. Build checklist (ordered; each step is one coding brief)

| # | Step | Done when |
|---|---|---|
| 1 | Create the repo, `git init`, scaffold per §4 and §5: package.json, vite, tsconfig, index.html, `src/` copies with a placeholder `App.tsx` showing the TitleBar only, `src-tauri` skeleton (`lib.rs`/`main.rs`/`build.rs`/manifest/conf/capabilities), `.gitignore`, `.gitattributes`, `licenses/NOTICE.txt`, temporary icons from `npm run tauri icon app-icon.svg` (simple SVG: rounded teal `#2ee6d6` monitor outline with a play triangle on `#090b0e`). | `npm install` succeeds. `npm run tauri dev` runs `pretauri` and opens the acrylic window with the reference-app-style title bar. Minimize, maximize and close work. |
| 2 | `scripts/fetch-ffmpeg.ps1` (§6.2). | A fresh run downloads, verifies and prints `ffmpeg version 9.1…` and the size. A second run prints `present` in under 1 s. A corrupted hash makes it fail. `git status` doesn't show the exe. |
| 3 | `error.rs`, `win/mod.rs`, `win/monitors.rs`, `win/desktop.rs`, `crop.rs` + unit tests, live test `layout`. | `cargo test` is green. `live layout` prints and passes the assertions in §12.2-1. |
| 4 | `we.rs` + fixtures + unit tests. Extend `layout` to print titles and playback. | Unit tests are green. The live test prints the title of the selected workshop item for both monitors (clone layout). |
| 5 | `win/icons.rs` + `icon_free_rect`, live test `icons`. | Prints icon rects on the primary monitor and a crop rect with the monitor's aspect (±1 px). The secondary monitor is `Clean`. |
| 6 | `capture.rs` (Readback, pool, RecordHandler) + `pacer.rs`, live test `capture_1s_each_monitor`. | Passes on both monitors. Running with `WEGRAB_EXPECT_ANIMATION=1` passes while WE animates. |
| 7 | `ffmpeg.rs` (locate, version, arg builders, spawn + Job Object, progress, stderr) + unit tests. `job.rs` still path + `naming.rs`. Live test `formats` for stills only. | Golden-arg tests are green. Four stills pass ffprobe. Settle the JPG `yuvj444p` fallback here. |
| 8 | `job.rs` clip path: stage 1, stage 2, loop, GIF two-pass, disk preflight and poll, cancel, cleanup. Live tests `formats` (all), `loop_seam`, `cancel`, `ffmpeg_missing`. | All live tests pass. ffprobe table matches §12.2-4. Settle FFV1 `bgr0`/`gbrp` here. |
| 9 | `preview.rs`, `settings.rs`, `commands.rs`, `AppState`, exit handling in `lib.rs`. | `npm run tauri dev`: devtools console `__TAURI__` invoke `get_desktop` returns the expected JSON. `preview-frame` events arrive at about 4 Hz per monitor. CPU check §12.4 passes. |
| 10 | Frontend: `api.ts`, `store.ts`, `format.ts`, components (§10), styles (§10.5), `App.tsx` layout (§10.6). | `npm run build` passes `tsc`. In the dev app: thumbnails are live and placed like the display arrangement; selecting a monitor persists across restarts; each format's controls appear; the estimate line updates. |
| 11 | End-to-end in the UI: a still and a clip per format, loop, icon crop, cancel, "Show in folder", open when done, folder picker, errors (`WEGRAB_FFMPEG` bad path → banner). | Each output opens in the default viewer or player. The file name matches `<title>_M<n>_<ts>.<ext>`. Cancel leaves no files. The banner appears for missing ffmpeg. |
| 12 | About modal + `open_licenses` + README (§14) + final icons. | The About modal shows the GPL credit, and "Open license files" opens the folder in the dev build. |
| 13 | `npm run tauri build`. Run `scripts/verify.ps1`. | Build succeeds. `src-tauri/target/release/ffmpeg.exe` exists. Install the NSIS setup to a temp dir: `ffmpeg.exe` and `licenses\` sit next to `we-grab.exe`, and the installed app captures a PNG. `verify.ps1` exits 0. `git status` shows only intended files. |

Commit after each step, using Conventional Commits.

---

## 14. README.md outline

1. **WE-Grab**: one-paragraph description and a screenshot placeholder.
2. **How it works**: WGC on the desktop window (Progman); no input, no WE changes; Windows 11 24H2+.
3. **Requirements**: Windows 11 24H2+ (x64), Wallpaper Engine; dev needs Rust ≥ 1.85, Node 22, WebView2.
4. **Develop**: `npm install` → `npm run tauri dev`, which fetches ffmpeg on first run. `npm run fetch-ffmpeg -- -Force`
   re-fetches.
5. **Build**: `npm run tauri build`, output in `src-tauri/target/release/bundle/nsis/`.
6. **Test**: `cargo test`, the live tests command, `scripts/verify.ps1`, and the env vars `WEGRAB_FFMPEG` and
   `WEGRAB_EXPECT_ANIMATION`.
7. **Formats**: the table from §7 with defaults.
8. **Tips**: WE pause settings; the 4K60 throughput note; GIF size.
9. **Licenses**: WE-Grab's GPL-3.0-or-later notice, the ffmpeg GPL-3.0 credit and source links (§6.1), and the
   release checklist item "attach the exact ffmpeg source and build configuration".

---

## 15. Risks and open questions

1. **Capture depends on the 24H2+ desktop tree.** Progman capture is proven only on Windows 11 24H2 or newer. On older builds
   WE sits in a top-level WorkerW. The fallback targets that window, but it is untested. Microsoft could change the
   desktop host again.
2. **MonitorN mapping.** `monitormap[path].location` as `N` is a heuristic, checked only in clone layout, where every
   monitor shows Monitor0. In "individual" layout a wrong mapping mislabels titles and file names only, never the
   pixels. If you use individual layout, confirm the labels once.
3. **Throughput at high resolution and fps.** 1440p60 needs about 885 MB/s through the pipe and real-time
   x264-ultrafast-qp0; 4K60 needs about 2 GB/s. Repeated frames are measured and warned about, never silent.
   Mitigations, if step 6/8 measurements fail:
   - (a) double-buffered staging textures, to avoid the Map stall;
   - (b) `-c:v utvideo` for the intermediate, which uses much less CPU but about 2× the disk;
   - (c) default fps 30.
4. **Disk use of the temp file.** About 0.5 B/px/frame is an estimate; noisy particle wallpapers can exceed it. The
   free-space poll aborts cleanly.
5. **GPL obligations** if WE-Grab is ever distributed (§6.1). The installer grows by about the size of `ffmpeg.exe`.
   Decided: WE-Grab is GPL-3.0-or-later and ffmpeg is GPL-3.0 (§6.1).
6. **"Pause when another app is focused".** If that WE setting is `pause`, focusing WE-Grab itself pauses the
   wallpaper. The app only warns. A "start delay" option would help but is not in the brief; offer it later if needed.
7. **HDR displays.** With Windows HDR on, `Bgra8` capture of DWM output can look washed out or clipped. Untested; the
   HDR behaviour was not tested.
8. **Desktop icons are part of the Progman capture.** Crop only removes them by shrinking the frame, so the output is
   smaller than native when the crop is on. The UI shows the resulting size; crop defaults to on only where icons
   exist.
9. **UI Automation on explorer** can be slow while explorer is busy. Bounded at 2 s, then degrades to "unknown".
10. **Borderless capture** relies on `IsBorderRequired=false`, which unpackaged Win32 apps get on Windows 11. If Windows
    changes that policy, a yellow border appears around the desktop while recording; the app falls back and warns.
11. **No audio.** WE audio-reactive wallpapers still react, but no sound is recorded.
