import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { currentMonitor, useStore } from "../store";
import { Popover } from "./Popover";

const win = getCurrentWindow();

const Icon = ({ d }: { d: string }) => (
  <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1">
    <path d={d} />
  </svg>
);

function Setting({ title, hint, on, onToggle }: { title: string; hint: string; on: boolean; onToggle: () => void }) {
  return (
    <div className="row" onClick={onToggle}>
      <span>
        <b>{title}</b>
        <small>{hint}</small>
      </span>
      <button role="switch" aria-checked={on} aria-label={title} className="switch" />
    </div>
  );
}

function Settings() {
  const livePreview = useStore((s) => s.settings?.livePreview ?? true);
  const openWhenDone = useStore((s) => s.settings?.openWhenDone ?? true);
  const update = useStore((s) => s.update);
  const setAbout = useStore((s) => s.setAbout);
  const setLivePreview = (on: boolean) => update({ livePreview: on });
  const setOpenWhenDone = (on: boolean) => update({ openWhenDone: on });
  const [open, setOpen] = useState(false);

  return (
    <Popover
      open={open}
      onClose={() => setOpen(false)}
      align="right"
      className="w320"
      anchor={
        <button className={open ? "toggled" : ""} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
          Settings
        </button>
      }
    >
      <Setting
        title="Live preview"
        hint="Shows each monitor's wallpaper at a few frames per second while the window is visible."
        on={livePreview}
        onToggle={() => setLivePreview(!livePreview)}
      />
      <Setting
        title="Open folder when done"
        hint="Reveals the saved file in Explorer after each capture."
        on={openWhenDone}
        onToggle={() => setOpenWhenDone(!openWhenDone)}
      />
      <div className="pm-sep" />
      <button
        className="pm-item"
        onClick={() => {
          setOpen(false);
          setAbout(true);
        }}
      >
        About &amp; licenses…
      </button>
    </Popover>
  );
}

const STATUS = { idle: "Idle", capturing: "Capturing", encoding: "Encoding", saving: "Saving" } as const;

export function TitleBar() {
  const running = useStore((s) => s.running);
  const phase = useStore((s) => s.job?.phase);
  const kind = useStore((s) => s.settings?.kind ?? "clip");
  const durationS = useStore((s) => s.settings?.durationS ?? 10);
  const desktop = useStore((s) => s.desktop);
  const hasMonitor = useStore((s) => currentMonitor(s) !== null);
  const start = useStore((s) => s.start);
  const cancel = useStore((s) => s.cancel);
  const [maximized, setMaximized] = useState(false);

  const status: keyof typeof STATUS = !running ? "idle" : phase === "encoding" ? "encoding" : phase === "finalizing" ? "saving" : "capturing";
  // Recording needs a desktop to read, ffmpeg to encode, WE to show something and a way to capture.
  const ready = !!desktop && !!desktop.ffmpeg && hasMonitor && desktop.weRunning && desktop.captureSupported;

  useEffect(() => {
    const sync = () => win.isMaximized().then(setMaximized);
    sync();
    const off = win.onResized(sync);
    return () => {
      off.then((f) => f());
    };
  }, []);

  return (
    <div className="titlebar" data-tauri-drag-region>
      <div className="brand">
        <span className={`dot${running ? " live" : ""}`} />
        <span className="name">WE-Grab</span>
        <span className={`status${running ? " live-text" : ""}`}>{STATUS[status]}</span>
      </div>
      <div className="actions">
        <Settings />
        <button className={running ? "danger" : "primary"} disabled={!running && !ready} onClick={running ? cancel : start}>
          {running ? "Cancel" : kind === "still" ? "Capture" : `Record ${durationS} s`}
        </button>
      </div>
      <div className="wc">
        <button aria-label="Minimize" onClick={() => win.minimize()}>
          <Icon d="M0 5h10" />
        </button>
        <button aria-label={maximized ? "Restore" : "Maximize"} onClick={() => win.toggleMaximize()}>
          <Icon d={maximized ? "M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7z" : "M.5.5h9v9h-9z"} />
        </button>
        <button className="close" aria-label="Close" onClick={() => win.close()}>
          <Icon d="M0 0l10 10M10 0L0 10" />
        </button>
      </div>
    </div>
  );
}
