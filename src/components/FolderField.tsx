import { useStore } from "../store";
import { Icon } from "./Icon";

/** The output folder: read-only path, Browse… (folder dialog) and Open (creates it if needed). */
export function FolderField() {
  const outDir = useStore((s) => s.settings?.outDir ?? "");
  const browse = useStore((s) => s.browseFolder);
  const open = useStore((s) => s.openFolder);
  return (
    <div className="field wide">
      <span>Folder</span>
      <div className="folder">
        <input readOnly value={outDir} title={outDir} aria-label="Output folder" />
        <button type="button" onClick={browse}>
          Browse…
        </button>
        <button type="button" onClick={open} disabled={!outDir}>
          <Icon name="folder" /> Open
        </button>
      </div>
    </div>
  );
}
