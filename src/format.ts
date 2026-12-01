// Format metadata, defaults and size/estimate maths. Pure: no Tauri, no React. The size rules mirror job.rs
// (`output_size`, `frame_counts`, `disk_need`); Rust is authoritative.

import type { Dither, Format, IconCrop, Kind, MonitorView, Scale, Settings } from "./api";

export interface QualityDef {
  key: "jpgQuality" | "webpQuality" | "mp4Crf" | "webmCrf" | "gifColors";
  label: string;
  min: number;
  max: number;
  step: number;
  hint?: string;
}

export interface FormatDef {
  label: string;
  kind: Kind;
  ext: string;
  quality?: QualityDef;
}

export const FORMATS: Record<Format, FormatDef> = {
  png: { label: "PNG (lossless)", kind: "still", ext: "png" },
  jpg: { label: "JPG", kind: "still", ext: "jpg", quality: { key: "jpgQuality", label: "Quality", min: 50, max: 100, step: 1 } },
  webp: { label: "WebP", kind: "still", ext: "webp", quality: { key: "webpQuality", label: "Quality", min: 50, max: 100, step: 1 } },
  mp4: {
    label: "MP4 (H.264)",
    kind: "clip",
    ext: "mp4",
    quality: { key: "mp4Crf", label: "Quality (CRF)", min: 12, max: 30, step: 1, hint: "Lower = better and bigger" },
  },
  webm: {
    label: "WebM (VP9)",
    kind: "clip",
    ext: "webm",
    quality: { key: "webmCrf", label: "Quality (CRF)", min: 15, max: 50, step: 1, hint: "Lower = better and bigger" },
  },
  gif: { label: "GIF", kind: "clip", ext: "gif", quality: { key: "gifColors", label: "Colors", min: 32, max: 256, step: 1 } },
  mkv: { label: "MKV (lossless FFV1)", kind: "clip", ext: "mkv" },
};

export const STILL_FORMATS: Format[] = ["png", "jpg", "webp"];
export const CLIP_FORMATS: Format[] = ["mp4", "webm", "gif", "mkv"];

/** The same defaults as `Settings::default()` in settings.rs: double-clicking a slider restores them. */
export const DEFAULTS = {
  jpgQuality: 92,
  webpQuality: 90,
  mp4Crf: 18,
  webmCrf: 28,
  gifColors: 256,
  durationS: 10,
  fadeS: 1,
} as const;

export const FPS_OPTIONS = [24, 30, 60];
export const GIF_FPS_OPTIONS = [10, 20, 25, 50];
export const DITHERS: { value: Dither; label: string }[] = [
  { value: "sierra", label: "Smooth" },
  { value: "bayer", label: "Pattern" },
  { value: "none", label: "None" },
];

export type SizeKey = "native" | "1080" | "720" | "custom";
export const SIZE_OPTIONS: { value: SizeKey; label: string }[] = [
  { value: "native", label: "Native" },
  { value: "1080", label: "1080p" },
  { value: "720", label: "720p" },
  { value: "custom", label: "Custom width…" },
];

export const CUSTOM_WIDTH = { min: 320, max: 7680, step: 2 };

export function sizeKey(scale: Scale): SizeKey {
  if (scale.mode === "native") return "native";
  return scale.mode === "height" ? (String(scale.value) as SizeKey) : "custom";
}

export function scaleFor(key: SizeKey, customWidth: number): Scale {
  if (key === "native") return { mode: "native" };
  if (key === "custom") return { mode: "width", value: customWidth };
  return { mode: "height", value: key === "1080" ? 1080 : 720 };
}

/** The format that applies to the current kind. */
export function activeFormat(s: Pick<Settings, "kind" | "stillFormat" | "clipFormat">): Format {
  return s.kind === "still" ? s.stillFormat : s.clipFormat;
}

export function activeFps(s: Pick<Settings, "kind" | "clipFormat" | "gifFps" | "fps">): number {
  return s.kind === "clip" && s.clipFormat === "gif" ? s.gifFps : s.fps;
}

/** The longest crossfade that fits: 3 s, and half the clip. */
export function maxFade(durationS: number): number {
  return Math.max(0.2, Math.min(3, Math.floor((durationS / 2) * 10) / 10));
}

/** The fade actually used for a clip: the setting pulled into 0.2 .. maxFade, in 0.1 steps. */
export function effectiveFade(fadeS: number, durationS: number): number {
  return Math.round(Math.min(Math.max(fadeS, 0.2), maxFade(durationS)) * 10) / 10;
}

const even = (x: number) => Math.max(2, Math.round(x) - (Math.round(x) % 2));

/** The scaled size. Never upscales; always even. `scale.value` carries the custom width. */
export function outputSize(src: { w: number; h: number }, scale: Scale): { w: number; h: number } {
  if (scale.mode === "height" && src.h > scale.value) {
    return { w: even((src.w * scale.value) / src.h), h: scale.value - (scale.value % 2) };
  }
  if (scale.mode === "width" && src.w > scale.value) {
    return { w: even(scale.value), h: even((src.h * scale.value) / src.w) };
  }
  return { w: src.w, h: src.h };
}

/** The region that is captured: the monitor, or its icon-free crop. */
export function captureSize(mon: MonitorView, cropIcons: boolean): { w: number; h: number } {
  const c: IconCrop = mon.iconCrop;
  if (cropIcons && c.state === "crop") return { w: c.rect.w, h: c.rect.h };
  return { w: mon.rect.w - (mon.rect.w % 2), h: mon.rect.h - (mon.rect.h % 2) };
}

export interface Estimate {
  /** Capture size and output size. */
  w: number;
  h: number;
  ow: number;
  oh: number;
  frames: number;
  /** Recorded frames, including the loop's extra ones. */
  recorded: number;
  fps: number;
  /** Temp file need in GB (0 for stills). */
  tempGB: number;
  /** Upper estimate of the final file in GB. */
  outGB: number;
  /** A GIF wider than 960 px. */
  gifLarge: boolean;
}

/** Frames, size and disk estimate for the current settings on `mon`, mirroring job.rs. */
export function estimate(s: Settings, mon: MonitorView): Estimate {
  const fmt = activeFormat(s);
  const fps = activeFps(s);
  const cap = captureSize(mon, s.cropIcons);
  const out = outputSize(cap, s.scale);
  const still = s.kind === "still";
  const n = still ? 1 : Math.max(1, Math.round(s.durationS * fps));
  const k = still || !s.loopEnabled ? 0 : Math.min(Math.max(1, Math.round(effectiveFade(s.fadeS, s.durationS) * fps)), Math.max(0, n - 1));
  const px = (w: number, h: number) => w * h;
  const temp = still ? 0 : (px(cap.w, cap.h) * (n + k)) / 2;
  const perFrame = fmt === "mkv" ? 1.5 : fmt === "gif" ? 0.3 : still ? 4 : 0.05;
  const outBytes = px(out.w, out.h) * n * perFrame;
  return {
    w: cap.w,
    h: cap.h,
    ow: out.w,
    oh: out.h,
    frames: n,
    recorded: n + k,
    fps,
    tempGB: temp / 1e9,
    outGB: outBytes / 1e9,
    gifLarge: fmt === "gif" && out.w > 960,
  };
}

const approxGB = (v: number) => (v < 0.1 ? "< 0.1 GB" : `≈ ${v.toFixed(1)} GB`);

/** `2560×1440 · 30 fps · 300 frames · temp ≈ 0.6 GB`, or the still's size and format. */
export function estimateLine(s: Settings, e: Estimate): string {
  const size = e.ow !== e.w || e.oh !== e.h ? `${e.w}×${e.h} → ${e.ow}×${e.oh}` : `${e.w}×${e.h}`;
  if (s.kind === "still") return `${size} · ${FORMATS[activeFormat(s)].ext.toUpperCase()}`;
  const loop = e.recorded > e.frames ? ` (+${e.recorded - e.frames} for the loop)` : "";
  return `${size} · ${e.fps} fps · ${e.frames} frames${loop} · temp ${approxGB(e.tempGB)} · file up to ${approxGB(e.outGB)}`;
}

export function fmtBytes(n: number): string {
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(n >= 1e7 ? 0 : 1)} MB`;
  return `${Math.max(1, Math.round(n / 1e3))} KB`;
}

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}
