import type { CSSProperties } from "react";

interface Props {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  unit?: string;
  /** Overrides the number shown next to the label. */
  format?: (v: number) => string;
  onChange: (v: number) => void;
  /** Double-click resets to this. */
  def: number;
  hint?: string;
  disabled?: boolean;
}

/** A labelled range input whose filled part follows the value (the `--p` custom property). */
export function Slider({ label, value, min, max, step, unit, format, onChange, def, hint, disabled }: Props) {
  const fill = max > min ? ((value - min) / (max - min)) * 100 : 0;
  const shown = format ? format(value) : value.toFixed(step < 1 ? 1 : 0);
  return (
    <label>
      <span>
        {label}
        <b>
          {shown}
          {unit ? ` ${unit}` : ""}
        </b>
      </span>
      <input
        type="range"
        style={{ "--p": `${Math.min(100, Math.max(0, fill))}%` } as CSSProperties}
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(Number(e.target.value))}
        onDoubleClick={() => onChange(def)}
      />
      {hint && <small>{hint}</small>}
    </label>
  );
}
