import type { Phase } from "../api";
import { useStore } from "../store";
import { Toast } from "./Toast";

const PHASE: Record<Phase, string> = {
  preparing: "Preparing",
  capturing: "Capturing",
  encoding: "Encoding",
  finalizing: "Saving",
};

/** Progress while a job runs (the size estimate lives in the Output panel). The toast floats above it. */
export function JobFooter() {
  const job = useStore((s) => s.job);
  const running = useStore((s) => s.running);

  let body = null;
  if (running) {
    const phase = job?.phase ?? "preparing";
    const parts: string[] = [];
    if (job) {
      parts.push(`${(job.elapsedMs / 1000).toFixed(1)} s`);
      if (job.framesTotal > 0) parts.push(`frame ${job.frames}/${job.framesTotal}`);
      if (job.late > 0) parts.push(`${job.late} late`);
    }
    const indeterminate = phase === "preparing" || !job;
    body = (
      <div className="job" role="status">
        <span className="label">{PHASE[phase]}</span>
        <small>{parts.join(" · ")}</small>
        <div className="progress" aria-hidden>
          <div className={indeterminate ? "indeterminate" : ""} style={indeterminate ? undefined : { width: `${job!.percent}%` }} />
        </div>
      </div>
    );
  }

  return (
    <footer className="footer">
      <Toast />
      {body ?? <small className="footer-est">&nbsp;</small>}
    </footer>
  );
}
