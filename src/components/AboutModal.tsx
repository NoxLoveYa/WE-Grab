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
          This app bundles <b>FFmpeg 9.1</b> (<span className="url">https://ffmpeg.org</span>), built by Gyan Doshi (
          <span className="url">https://www.gyan.dev/ffmpeg/builds/</span>), licensed under <b>GPLv3</b>. It includes x264, libvpx
          and libwebp. Source: <span className="url">https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz</span>; build configuration:
          licenses/ffmpeg-build-README.txt.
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
