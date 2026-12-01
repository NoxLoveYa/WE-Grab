# WE-Grab

Captures Wallpaper Engine's live wallpaper at each monitor's native resolution. The full README comes at step 12 of `PLAN.md`.

## Develop

```
npm install
npm run tauri dev
```

`npm run tauri dev` runs `scripts/fetch-ffmpeg.ps1` first, which downloads the pinned ffmpeg on the first run.
`npm run fetch-ffmpeg -- -Force` re-fetches it.
