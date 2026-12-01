import { useEffect, useState, type CSSProperties } from "react";
import type { MonitorView } from "../api";
import { currentMonitor, useStore } from "../store";
import { Icon } from "./Icon";

/** A monitor whose picture hasn't changed for this long probably shows a paused wallpaper. */
const PAUSED_AFTER_MS = 3000;
const MAX_HEIGHT = 280;
const GAP = 6;

/** Re-renders every second while `on`, so "Paused?" can appear without a new frame (a still desktop sends none). */
function useNow(on: boolean) {
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (!on) return;
    const t = setInterval(() => setNow(performance.now()), 1000);
    return () => clearInterval(t);
  }, [on]);
  return now;
}

function Tile({ mon, now }: { mon: MonitorView; now: number }) {
  // One selector per field: the whole store would re-render every tile on any change (each preview frame, each job tick).
  const settings = useStore((s) => s.settings);
  const desktop = useStore((s) => s.desktop);
  const thumb = useStore((s) => s.thumbs[mon.id]);
  const changedAt = useStore((s) => s.lastChange[mon.id]);
  const previewOn = useStore((s) => s.previewOn);
  const running = useStore((s) => s.running);
  const select = useStore((s) => s.selectMonitor);
  const virtual = desktop!.virtualRect;
  const selected = currentMonitor({ settings, desktop })?.id === mon.id;
  const crop = mon.iconCrop;
  const paused = previewOn && thumb !== undefined && changedAt !== undefined && now - changedAt > PAUSED_AFTER_MS;
  const pct = (v: number, of: number) => `${(v / of) * 100}%`;
  const style: CSSProperties = {
    left: `calc(${pct(mon.rect.x - virtual.x, virtual.w)} + ${GAP / 2}px)`,
    top: `calc(${pct(mon.rect.y - virtual.y, virtual.h)} + ${GAP / 2}px)`,
    width: `calc(${pct(mon.rect.w, virtual.w)} - ${GAP}px)`,
    height: `calc(${pct(mon.rect.h, virtual.h)} - ${GAP}px)`,
  };

  return (
    <button
      type="button"
      className="mon"
      style={style}
      aria-pressed={selected}
      disabled={running}
      title={mon.label}
      onClick={() => select(mon.id)}
    >
      {thumb ? <img src={thumb} alt="" draggable={false} /> : <div className="mon-empty">{mon.label}</div>}
      {settings?.cropIcons && crop.state === "crop" && (
        <span
          className="crop"
          style={{
            left: pct(crop.rect.x, mon.rect.w),
            top: pct(crop.rect.y, mon.rect.h),
            width: pct(crop.rect.w, mon.rect.w),
            height: pct(crop.rect.h, mon.rect.h),
          }}
        />
      )}
      <span className="mon-tag">
        {`M${mon.index} ${mon.rect.w}×${mon.rect.h}`}
        {mon.primary && " ★"}
      </span>
      <span className="badges">
        {(crop.state === "crop" || crop.state === "covered") && <span className="badge">Icons</span>}
        {!mon.weActive && <span className="badge">No WE</span>}
        {paused && <span className="badge">Paused?</span>}
      </span>
      {running && selected && <span className="busy">{settings?.kind === "still" ? "Capturing…" : "Recording…"}</span>}
    </button>
  );
}

/** One line about the selected monitor: its wallpaper and what the icon crop would do. */
function Info({ mon }: { mon: MonitorView }) {
  const c = mon.iconCrop;
  const parts: string[] = [];
  const w = mon.wallpaper;
  parts.push(w ? (w.kind ? `${w.title} · ${w.kind}` : w.title) : "No wallpaper info");
  let warn = false;
  if (c.state === "crop") {
    const pct = Math.round(c.fraction * 100);
    parts.push(`${c.icons} ${c.icons === 1 ? "icon" : "icons"} → crop ${c.rect.w}×${c.rect.h} (${pct}%)`);
    warn = c.fraction < 0.5;
    if (warn) parts.push(`Icons cover much of this monitor; crop keeps ${pct}% width`);
  } else if (c.state === "covered") {
    warn = true;
    parts.push(`${c.icons} ${c.icons === 1 ? "icon" : "icons"} cover this monitor; the capture keeps the full monitor, icons included`);
  } else if (c.state === "clean") {
    parts.push("no desktop icons");
  } else {
    parts.push("icon positions unavailable");
  }
  return <p className={`mon-info${warn ? " warn" : ""}`}>{parts.join(" · ")}</p>;
}

export function MonitorPicker() {
  const desktop = useStore((s) => s.desktop);
  const settings = useStore((s) => s.settings);
  const running = useStore((s) => s.running);
  const previewOn = useStore((s) => s.previewOn);
  const refresh = useStore((s) => s.refreshDesktop);
  const now = useNow(previewOn);

  const mons = desktop?.monitors ?? [];
  const mon = currentMonitor({ settings, desktop });
  const v = desktop?.virtualRect;

  return (
    <section className="panel">
      <div className="panel-head">
        <span className="label">Monitor</span>
        <button className="ghost" onClick={() => refresh()} disabled={running} title="Rescan monitors and desktop icons" aria-label="Refresh">
          <Icon name="reset" />
          <span>Refresh</span>
        </button>
      </div>
      {!desktop && <p className="mon-info">Loading…</p>}
      {desktop && mons.length === 0 && <p className="mon-info">No monitors found.</p>}
      {desktop && v && mons.length > 0 && (
        <>
          <div
            className="monitors"
            style={{ aspectRatio: `${v.w} / ${v.h}`, width: `min(100%, ${Math.round((MAX_HEIGHT * v.w) / v.h)}px)` }}
          >
            {mons.map((m) => (
              <Tile key={m.id} mon={m} now={now} />
            ))}
          </div>
          {mon && <Info mon={mon} />}
        </>
      )}
    </section>
  );
}
