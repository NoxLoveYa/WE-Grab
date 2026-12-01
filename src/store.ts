import { create } from "zustand";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AppError,
  type DesktopState,
  type JobEvent,
  type JobProgress,
  type JobRequest,
  type MonitorView,
  type Settings,
} from "./api";
import { FORMATS, activeFormat, activeFps, effectiveFade, fileName, fmtBytes } from "./format";

export type Notice = { text: string; action?: { label: string; run: () => void } };

/** Width of the preview thumbnails Rust sends. */
const PREVIEW_WIDTH = 384;
const SAVE_DELAY_MS = 300;
const FOCUS_REFRESH_MS = 2000;

interface State {
  settings: Settings | null;
  desktop: DesktopState | null;
  thumbs: Record<string, string>;
  /** performance.now() of the last thumbnail that differed from the one before, per monitor. */
  lastChange: Record<string, number>;
  /** The preview session is running (thumbnails are being delivered). */
  previewOn: boolean;
  job: JobProgress | null;
  running: boolean;
  /** Warnings of the last finished job. */
  warnings: string[];
  error: AppError | null;
  notice: Notice | null;
  /** Bumped on every toast so repeating the same message restarts its timer. */
  noticeSeq: number;
  aboutOpen: boolean;

  init: () => Promise<void>;
  refreshDesktop: () => Promise<void>;
  update: (patch: Partial<Settings>) => void;
  selectMonitor: (id: string) => void;
  browseFolder: () => Promise<void>;
  openFolder: () => Promise<void>;
  start: () => Promise<void>;
  cancel: () => Promise<void>;
  setPreviewActive: (on: boolean) => Promise<void>;
  say: (text: string, action?: Notice["action"]) => void;
  dismissError: () => void;
  dismissNotice: () => void;
  dismissWarnings: () => void;
  setAbout: (open: boolean) => void;
}

const toError = (e: unknown): AppError => {
  if (e && typeof e === "object" && "message" in e) {
    const x = e as Partial<AppError>;
    return { kind: x.kind ?? "io", message: String(x.message), detail: x.detail ?? null };
  }
  return { kind: "io", message: String(e), detail: null };
};

/** A string that changes when a monitor is added, removed or moved. */
const layoutOf = (d: DesktopState | null) =>
  (d?.monitors ?? []).map((m) => `${m.id}@${m.rect.x},${m.rect.y},${m.rect.w},${m.rect.h}`).join("|");

/** The selected monitor, or the primary (or first) one when the saved id is gone. */
export function currentMonitor(s: Pick<State, "settings" | "desktop">): MonitorView | null {
  const mons = s.desktop?.monitors ?? [];
  return mons.find((m) => m.id === s.settings?.monitorId) ?? mons.find((m) => m.primary) ?? mons[0] ?? null;
}

export const useStore = create<State>((set, get) => {
  let initialized = false;
  let minimized = false;
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let lastFocusRefresh = 0;

  const fail = (e: unknown) => set({ error: toError(e) });
  const say = (text: string, action?: Notice["action"]) =>
    set((s) => ({ notice: { text, action }, noticeSeq: s.noticeSeq + 1 }));

  /** Starts or stops the preview to match what should be happening now. */
  const applyPreview = async () => {
    const { settings, running, previewOn } = get();
    const want = !!settings?.livePreview && !running && !minimized && !document.hidden;
    if (want === previewOn) return;
    try {
      if (want) {
        await api.previewStart(PREVIEW_WIDTH);
        // Fresh baseline, so "Paused?" counts from now and not from before the preview was stopped.
        const now = performance.now();
        set((s) => ({
          previewOn: true,
          lastChange: Object.fromEntries((s.desktop?.monitors ?? []).map((m) => [m.id, now])),
        }));
      } else {
        await api.previewStop();
        set({ previewOn: false });
      }
    } catch (e) {
      // A preview that can't start (no desktop window, capture refused) is already explained by the banners.
      console.warn("preview", e);
    }
  };
  // Calls run one after another: a start racing a stop could otherwise leave the preview on in a hidden window.
  let previewQueue: Promise<void> = Promise.resolve();
  const syncPreview = () => (previewQueue = previewQueue.then(applyPreview));
  /** The preview session ended by itself (Explorer restarted, the resolution changed): drop it and start a fresh one. */
  const restartPreview = () =>
    (previewQueue = previewQueue.then(async () => {
      await api.previewStop().catch(() => {});
      set({ previewOn: false });
      await applyPreview();
    }));

  const onJob = (e: JobEvent) => {
    switch (e.type) {
      case "progress":
        set({ job: e });
        return;
      case "done": {
        set({ running: false, job: null, warnings: e.warnings });
        say(`Saved ${fileName(e.path)} · ${fmtBytes(e.bytes)}`, { label: "Show in folder", run: () => api.reveal().catch(fail) });
        if (get().settings?.openWhenDone) api.reveal().catch(fail);
        break;
      }
      case "failed":
        set({ running: false, job: null, error: e.error });
        break;
      case "cancelled":
        set({ running: false, job: null });
        say("Cancelled");
        break;
    }
    set({ previewOn: false });
    void syncPreview();
  };

  return {
    settings: null,
    desktop: null,
    thumbs: {},
    lastChange: {},
    previewOn: false,
    job: null,
    running: false,
    warnings: [],
    error: null,
    notice: null,
    noticeSeq: 0,
    aboutOpen: false,

    init: async () => {
      if (initialized) return;
      initialized = true;
      try {
        await api.onPreview((f) =>
          set((s) => ({
            thumbs: { ...s.thumbs, [f.monitorId]: f.dataUrl },
            lastChange: f.changed ? { ...s.lastChange, [f.monitorId]: performance.now() } : s.lastChange,
          })),
        );
        await api.onDesktopChanged(() => {
          void get().refreshDesktop();
          void restartPreview();
        });
        await api.onJob(onJob);

        set({ settings: await api.getSettings() });
        await get().refreshDesktop();
        const mon = currentMonitor(get());
        if (mon && mon.id !== get().settings?.monitorId) get().update({ monitorId: mon.id });

        const win = getCurrentWindow();
        const checkMinimized = () => win.isMinimized().then((m) => get().setPreviewActive(!m));
        document.addEventListener("visibilitychange", () => void syncPreview());
        await win.onResized(() => void checkMinimized());
        window.addEventListener("focus", () => {
          if (Date.now() - lastFocusRefresh < FOCUS_REFRESH_MS) return;
          lastFocusRefresh = Date.now();
          void get().refreshDesktop();
          // A preview that couldn't restart (Explorer was still coming back) gets another try.
          void syncPreview();
        });
        await checkMinimized();
      } catch (e) {
        fail(e);
      }
    },

    refreshDesktop: async () => {
      try {
        const before = layoutOf(get().desktop);
        const desktop = await api.getDesktop();
        set({ desktop });
        // The selected monitor may have been unplugged: fall back to the primary one.
        const mon = currentMonitor(get());
        if (mon && get().settings && mon.id !== get().settings?.monitorId) get().update({ monitorId: mon.id });
        // The layout changed under a running preview: restart it so its crops match the new monitors.
        if (get().previewOn && before !== layoutOf(desktop)) await restartPreview();
      } catch (e) {
        fail(e);
      }
    },

    update: (patch) => {
      const cur = get().settings;
      if (!cur) return;
      set({ settings: { ...cur, ...patch } });
      clearTimeout(saveTimer);
      saveTimer = setTimeout(() => {
        const s = get().settings;
        if (s) api.saveSettings(s).catch(fail);
      }, SAVE_DELAY_MS);
      if ("livePreview" in patch) void syncPreview();
    },

    selectMonitor: (id) => get().update({ monitorId: id }),

    browseFolder: async () => {
      try {
        const dir = await open({ directory: true, defaultPath: get().settings?.outDir ?? undefined });
        if (typeof dir !== "string") return;
        // Same rule as Rust: a local absolute path (a drive letter), not a network share.
        if (!/^[A-Za-z]:[\\/]/.test(dir)) {
          fail({ kind: "invalid", message: "Pick a folder on a local drive, such as C:\\Videos. Network shares aren't supported." });
          return;
        }
        get().update({ outDir: dir });
      } catch (e) {
        fail(e);
      }
    },

    openFolder: async () => {
      try {
        await api.openDir();
      } catch (e) {
        fail(e);
      }
    },

    start: async () => {
      const { settings, running } = get();
      const mon = currentMonitor(get());
      if (!settings || !mon || running || !settings.outDir) return;
      const format = activeFormat(settings);
      const q = FORMATS[format].quality;
      const clip = settings.kind === "clip";
      const req: JobRequest = {
        monitorId: mon.id,
        kind: settings.kind,
        format,
        quality: format === "gif" || !q ? 0 : (settings[q.key] as number),
        webpLossless: settings.webpLossless,
        gifColors: settings.gifColors,
        gifDither: settings.gifDither,
        durationS: settings.durationS,
        fps: activeFps(settings),
        scale: settings.scale,
        loopFadeS: clip && settings.loopEnabled ? effectiveFade(settings.fadeS, settings.durationS) : null,
        cropIcons: settings.cropIcons,
        outDir: settings.outDir,
      };
      // Flush any pending settings edit first: the job and the file on disk should agree.
      clearTimeout(saveTimer);
      api.saveSettings(settings).catch(fail);
      // Rust stops the preview as the job starts. Mark it off first: the job's first events can arrive before
      // `startJob` resolves, and a late write of `false` would clobber a preview restarted after a very short job.
      set({ running: true, previewOn: false, error: null, warnings: [], job: null });
      try {
        await api.startJob(req);
      } catch (e) {
        set({ running: false });
        fail(e);
        void syncPreview();
      }
    },

    cancel: async () => {
      try {
        await api.cancelJob();
      } catch (e) {
        fail(e);
      }
    },

    /** The window is on screen (not minimized): the preview runs only then. */
    setPreviewActive: async (on) => {
      minimized = !on;
      await syncPreview();
    },

    say,
    dismissError: () => set({ error: null }),
    dismissNotice: () => set({ notice: null }),
    dismissWarnings: () => set({ warnings: [] }),
    setAbout: (aboutOpen) => set({ aboutOpen }),
  };
});
