import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { api } from "../api";
import { useStore } from "../store";

export function AboutModal() {
  const open = useStore((s) => s.aboutOpen);
  const setAbout = useStore((s) => s.setAbout);
  const [version, setVersion] = useState("");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getVersion().then(setVersion).catch(() => {});
  }, []);

  useEffect(() => {
    if (!open) return;
    setError(null);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setAbout(false);
    document.addEventListener("keydown", esc);
    return () => document.removeEventListener("keydown", esc);
  }, [open, setAbout]);

  if (!open) return null;

  return (
    <div className="backdrop" onMouseDown={() => setAbout(false)}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby="about-title" onMouseDown={(e) => e.stopPropagation()}>
        <h2 id="about-title">
          WE-Grab <small className="ver">{version && `v${version}`}</small>
        </h2>
        <p>
          Captures Wallpaper Engine's live wallpaper at each monitor's native resolution, without touching your screen. No
          input is sent and no Wallpaper Engine setting is changed.
        </p>
        <p>
          WE-Grab is free software under the <b>GNU GPL v3 or later</b>, with no warranty. The license text is in the
          LICENSE file next to the app.
        </p>
        <p>
          It bundles <b>FFmpeg</b> (<span className="url">https://ffmpeg.org</span>), licensed under <b>GPL-3.0</b> and built from
          source with libx264, libvpx, libwebp and zlib plus FFmpeg's built-in encoders. WE-Grab runs it as a separate program and
          does not link it. The exact sources and build configuration are attached to each GitHub release
          (ffmpeg-sources-&lt;version&gt;.tar.xz).
        </p>
        {error && <div className="modal-error">{error}</div>}
        <div className="modal-actions">
          <button onClick={() => api.openLicenses().catch((e) => setError(e?.message ?? String(e)))}>Open license files</button>
          <button className="primary" onClick={() => setAbout(false)}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}
