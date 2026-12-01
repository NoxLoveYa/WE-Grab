import { useEffect, useRef } from "react";
import { useStore } from "./store";
import { AboutModal } from "./components/AboutModal";
import { JobFooter } from "./components/JobFooter";
import { MonitorPicker } from "./components/MonitorPicker";
import { OutputPanel } from "./components/OutputPanel";
import { TitleBar } from "./components/TitleBar";

/** Everything that needs the user's attention above the panels. */
function Banners() {
  const desktop = useStore((s) => s.desktop);
  const warnings = useStore((s) => s.warnings);
  const error = useStore((s) => s.error);
  const refresh = useStore((s) => s.refreshDesktop);
  const dismissError = useStore((s) => s.dismissError);
  const dismissWarnings = useStore((s) => s.dismissWarnings);

  return (
    <>
      {desktop?.ffmpegError && (
        <div className="banner error static" role="alert">
          {desktop.ffmpegError.message}
        </div>
      )}
      {desktop && !desktop.captureSupported && (
        <div className="banner error static" role="alert">
          Windows refused to capture the desktop. WE-Grab needs Windows 11 24H2 or newer.
        </div>
      )}
      {desktop && !desktop.weRunning && (
        <div className="banner warn">
          <span>Wallpaper Engine isn't running. Start it, then press Refresh.</span>
          <button onClick={() => refresh()}>Refresh</button>
        </div>
      )}
      {desktop?.warnings.map((w) => (
        <div className="banner warn" key={w}>
          <span>{w}</span>
        </div>
      ))}
      {warnings.length > 0 && (
        <div className="banner warn">
          <span>
            {warnings.map((w) => (
              <span className="line" key={w}>
                {w}
              </span>
            ))}
          </span>
          <button onClick={dismissWarnings}>Dismiss</button>
        </div>
      )}
      {error && (
        <div className="banner error" role="alert" onClick={dismissError} title="Click to dismiss">
          {error.message}
          {error.detail && (
            <details onClick={(e) => e.stopPropagation()}>
              <summary>Details</summary>
              <pre>{error.detail}</pre>
            </details>
          )}
        </div>
      )}
    </>
  );
}

export default function App() {
  const init = useRef(false);

  useEffect(() => {
    if (init.current) return;
    init.current = true;
    useStore.getState().init();
  }, []);

  return (
    <>
      <TitleBar />
      <AboutModal />
      <div className="scroll">
        <div className="app">
          <Banners />
          <MonitorPicker />
          <OutputPanel />
        </div>
      </div>
      <JobFooter />
    </>
  );
}
