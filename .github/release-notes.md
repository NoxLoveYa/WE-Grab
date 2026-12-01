## WE-Grab {{VERSION}}

WE-Grab captures [Wallpaper Engine](https://www.wallpaperengine.io/)'s live wallpaper at each monitor's native
resolution, as a still (PNG, JPG, WebP) or a clip (MP4, WebM, GIF, lossless MKV). It needs **Windows 11 24H2 or newer
(x64)** and Wallpaper Engine (Steam).

### Download

| File | What it is |
|---|---|
| `WE-Grab_{{VERSION}}_x64-setup.exe` | Installer. |
| `WE-Grab_{{VERSION}}_x64-portable.zip` | Unzip anywhere and run `we-grab.exe`. Settings stay in a `data` folder next to it. |
| `ffmpeg-sources-{{FFMPEG}}.tar.xz` | The exact source of the bundled ffmpeg, its libraries and the build scripts (see below). |
| `SHA256SUMS.txt` | SHA-256 of the files above: `sha256sum -c SHA256SUMS.txt`. |

### Before you run it

- **SmartScreen.** The builds are not code-signed, so Windows may show "Windows protected your PC / unknown publisher".
  Choose *More info* > *Run anyway* if you trust this download. Compare the file's SHA-256 with `SHA256SUMS.txt` first.
- **WebView2.** The app's window needs the Microsoft Edge WebView2 Runtime. Windows 11 includes it. On Windows 10 the
  installer downloads it when it is missing; with the portable zip, install it yourself from
  <https://developer.microsoft.com/microsoft-edge/webview2/>.

### Licenses and source code

- WE-Grab is free software under the **GNU GPL, version 3 or later**. Its source is this repository at tag `{{TAG}}`.
- It bundles **FFmpeg {{FFMPEG}}**, licensed under **GPL-3.0**. That ffmpeg is a minimal build made from source by this
  repository's GitHub Actions (`ffmpeg` workflow), with libx264, libvpx (VP9), libwebp and zlib plus FFmpeg's own
  encoders. `ffmpeg-sources-{{FFMPEG}}.tar.xz` holds the exact sources that were compiled, the build scripts, the
  configure lines and the license text of each library; this is the Corresponding Source for the bundled ffmpeg.
  WE-Grab runs ffmpeg as a separate program and does not link it.
- SHA-256 of the bundled `ffmpeg.exe`: `{{FFMPEG_SHA256}}`
- The license texts are also in the `licenses` folder of the installed app and of the portable zip.
