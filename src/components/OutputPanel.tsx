import { useShallow } from "zustand/react/shallow";
import type { Dither, Format, Kind } from "../api";
import {
  CLIP_FORMATS,
  CUSTOM_WIDTH,
  DEFAULTS,
  DITHERS,
  FORMATS,
  FPS_OPTIONS,
  GIF_FPS_OPTIONS,
  SIZE_OPTIONS,
  STILL_FORMATS,
  activeFormat,
  effectiveFade,
  estimate,
  estimateLine,
  maxFade,
  scaleFor,
  sizeKey,
  type SizeKey,
} from "../format";
import { currentMonitor, useStore } from "../store";
import { FolderField } from "./FolderField";
import { Segmented } from "./Segmented";
import { Select } from "./Select";
import { Slider } from "./Slider";

function Toggle({ title, hint, on, onToggle }: { title: string; hint: string; on: boolean; onToggle: () => void }) {
  return (
    <div className="field tgl" onClick={onToggle}>
      <span>
        <b>{title}</b>
        <small>{hint}</small>
      </span>
      <button
        type="button"
        role="switch"
        aria-checked={on}
        aria-label={title}
        className="switch"
        onClick={(e) => {
          e.stopPropagation();
          onToggle();
        }}
      />
    </div>
  );
}

/** The format-specific quality controls: a slider, the WebP lossless switch or the GIF colour options. */
function QualityControls() {
  const s = useStore((st) => st.settings)!;
  const update = useStore((st) => st.update);
  const fmt = activeFormat(s);
  const q = FORMATS[fmt].quality;
  if (!q) return null;
  const slider = (
    <Slider
      label={q.label}
      value={s[q.key]}
      min={q.min}
      max={q.max}
      step={q.step}
      hint={q.hint}
      def={DEFAULTS[q.key]}
      disabled={fmt === "webp" && s.webpLossless}
      onChange={(v) => update({ [q.key]: v })}
    />
  );
  return (
    <>
      {slider}
      {fmt === "webp" && (
        <Toggle
          title="Lossless"
          hint="Exact pixels, larger file"
          on={s.webpLossless}
          onToggle={() => update({ webpLossless: !s.webpLossless })}
        />
      )}
      {fmt === "gif" && (
        <label>
          Dither
          <Select
            value={s.gifDither}
            options={DITHERS}
            onChange={(v) => update({ gifDither: v as Dither })}
          />
        </label>
      )}
    </>
  );
}

function ClipControls() {
  const s = useStore((st) => st.settings)!;
  const weFps = useStore((st) => st.desktop?.weFps ?? null);
  const update = useStore((st) => st.update);
  const gif = s.clipFormat === "gif";
  const fpsOptions = gif ? GIF_FPS_OPTIONS : FPS_OPTIONS;
  const fadeMax = maxFade(s.durationS);
  const key = sizeKey(s.scale);

  return (
    <>
      <Slider
        label="Duration"
        value={s.durationS}
        min={1}
        max={60}
        step={1}
        unit="s"
        def={DEFAULTS.durationS}
        onChange={(durationS) => update({ durationS })}
      />
      <label>
        FPS
        <Select
          value={String(gif ? s.gifFps : s.fps)}
          options={fpsOptions.map((f) => ({ value: String(f), label: String(f) }))}
          onChange={(v) => update(gif ? { gifFps: Number(v) } : { fps: Number(v) })}
        />
        {weFps && <small>Wallpaper Engine renders at {weFps} fps</small>}
      </label>
      <label>
        Size
        <Select
          value={key}
          options={SIZE_OPTIONS}
          onChange={(v) => update({ scale: scaleFor(v as SizeKey, s.customWidth) })}
        />
        {key === "custom" && (
          <input
            type="number"
            aria-label="Custom width in pixels"
            min={CUSTOM_WIDTH.min}
            max={CUSTOM_WIDTH.max}
            step={CUSTOM_WIDTH.step}
            value={s.customWidth}
            onChange={(e) => {
              const w = Math.min(CUSTOM_WIDTH.max, Math.max(CUSTOM_WIDTH.min, Math.round(Number(e.target.value) || CUSTOM_WIDTH.min)));
              update({ customWidth: w, scale: scaleFor("custom", w) });
            }}
          />
        )}
      </label>
      <Toggle
        title="Seamless loop"
        hint="Crossfades the end into the start"
        on={s.loopEnabled}
        onToggle={() => update({ loopEnabled: !s.loopEnabled })}
      />
      <Slider
        label="Crossfade"
        value={effectiveFade(s.fadeS, s.durationS)}
        min={0.2}
        max={fadeMax}
        step={0.1}
        unit="s"
        def={DEFAULTS.fadeS}
        disabled={!s.loopEnabled}
        onChange={(fadeS) => update({ fadeS })}
      />
    </>
  );
}

export function OutputPanel() {
  const { s, mon, running } = useStore(
    useShallow((st) => ({ s: st.settings, mon: currentMonitor(st), running: st.running })),
  );
  const update = useStore((st) => st.update);
  if (!s) return null;

  const kind = s.kind;
  const fmt = activeFormat(s);
  const formats: Format[] = kind === "still" ? STILL_FORMATS : CLIP_FORMATS;
  const est = mon ? estimate(s, mon) : null;
  const clean = mon?.iconCrop.state === "clean";

  return (
    <section className="panel">
      <div className="panel-head">
        <span className="label">Output</span>
      </div>
      <fieldset className="params" disabled={running}>
        <div className="field">
          <span>Capture</span>
          <Segmented<Kind>
            label="Capture type"
            value={kind}
            options={[
              { value: "still", label: "Still" },
              { value: "clip", label: "Clip" },
            ]}
            onChange={(k) => update({ kind: k })}
          />
        </div>
        <label>
          Format
          <Select
            value={fmt}
            options={formats.map((f) => ({ value: f, label: FORMATS[f].label }))}
            onChange={(v) => update(kind === "still" ? { stillFormat: v as Format } : { clipFormat: v as Format })}
          />
        </label>
        <QualityControls />
        {kind === "clip" && <ClipControls />}
        <Toggle
          title="Crop out desktop icons"
          hint={clean ? "This monitor has no desktop icons" : "Keeps the largest icon-free area at the monitor's shape"}
          on={s.cropIcons}
          onToggle={() => update({ cropIcons: !s.cropIcons })}
        />
        <FolderField />
        {est && (
          <small className="estimate">
            {estimateLine(s, est)}
            {est.gifLarge && <span className="warn"> · Large GIF: expect tens of MB. 720p recommended</span>}
          </small>
        )}
      </fieldset>
    </section>
  );
}
