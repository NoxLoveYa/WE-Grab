import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}
/** `rect` is monitor-local, `icons` counts the desktop icons on that monitor. */
export type IconCrop =
  | { state: "clean" }
  | { state: "unknown" }
  | { state: "crop"; rect: Rect; fraction: number; icons: number }
  /** Icons leave no free area: a capture falls back to the whole monitor. */
  | { state: "covered"; icons: number };
export interface WallpaperInfo {
  title: string;
  kind: string | null;
  file: string;
}
export interface MonitorView {
  id: string;
  index: number;
  label: string;
  rect: Rect;
  primary: boolean;
  dpi: number;
  weActive: boolean;
  wallpaper: WallpaperInfo | null;
  iconCrop: IconCrop;
}
export interface AppError {
  kind: string;
  message: string;
  detail: string | null;
}
export interface DesktopState {
  monitors: MonitorView[];
  virtualRect: Rect;
  weRunning: boolean;
  warnings: string[];
  captureSupported: boolean;
  ffmpeg: string | null;
  ffmpegError: AppError | null;
  weFps: number | null;
}

export type Kind = "still" | "clip";
export type Format = "png" | "jpg" | "webp" | "webm" | "mp4" | "gif" | "mkv";
export type Dither = "sierra" | "bayer" | "none";
export type Scale = { mode: "native" } | { mode: "height"; value: 1080 | 720 } | { mode: "width"; value: number };

export interface Settings {
  outDir: string | null;
  monitorId: string | null;
  kind: Kind;
  stillFormat: Format;
  clipFormat: Format;
  jpgQuality: number;
  webpQuality: number;
  webpLossless: boolean;
  mp4Crf: number;
  webmCrf: number;
  gifColors: number;
  gifDither: Dither;
  gifFps: number;
  durationS: number;
  fps: number;
  scale: Scale;
  customWidth: number;
  loopEnabled: boolean;
  fadeS: number;
  cropIcons: boolean;
  openWhenDone: boolean;
  livePreview: boolean;
}

export interface JobRequest {
  monitorId: string;
  kind: Kind;
  format: Format;
  quality: number;
  webpLossless: boolean;
  gifColors: number;
  gifDither: Dither;
  durationS: number;
  fps: number;
  scale: Scale;
  loopFadeS: number | null;
  cropIcons: boolean;
  outDir: string;
}

export type Phase = "preparing" | "capturing" | "encoding" | "finalizing";
export type JobProgress = {
  type: "progress";
  phase: Phase;
  elapsedMs: number;
  frames: number;
  framesTotal: number;
  percent: number;
  repeated: number;
  late: number;
  dropped: number;
};
export type JobEvent =
  | JobProgress
  | { type: "done"; path: string; bytes: number; width: number; height: number; frames: number; warnings: string[] }
  | { type: "failed"; error: AppError }
  | { type: "cancelled" };

export interface PreviewFrame {
  monitorId: string;
  dataUrl: string;
  width: number;
  height: number;
  changed: boolean;
}

export const api = {
  getDesktop: () => invoke<DesktopState>("get_desktop"),
  previewStart: (maxWidth: number) => invoke<void>("preview_start", { maxWidth }),
  previewStop: () => invoke<void>("preview_stop"),
  startJob: (req: JobRequest) => invoke<void>("start_job", { req }),
  cancelJob: () => invoke<void>("cancel_job"),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  /** Shows the last saved file in Explorer. Rust remembers it: the UI never passes a path. */
  reveal: () => invoke<void>("reveal"),
  /** Opens the saved output folder. */
  openDir: () => invoke<void>("open_dir"),
  openLicenses: () => invoke<void>("open_licenses"),
  onPreview: (cb: (f: PreviewFrame) => void) => listen<PreviewFrame>("preview-frame", (e) => cb(e.payload)),
  onDesktopChanged: (cb: () => void) => listen("desktop-changed", () => cb()),
  onJob: (cb: (e: JobEvent) => void) => listen<JobEvent>("job", (e) => cb(e.payload)),
};
