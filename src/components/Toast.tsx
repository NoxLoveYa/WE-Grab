import { useEffect } from "react";
import { useStore } from "../store";
import { Icon } from "./Icon";

export function Toast() {
  const notice = useStore((s) => s.notice);
  const seq = useStore((s) => s.noticeSeq);
  const dismissNotice = useStore((s) => s.dismissNotice);

  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(dismissNotice, 4000 + notice.text.length * 40);
    return () => clearTimeout(t);
  }, [notice, seq, dismissNotice]);

  if (!notice) return null;
  return (
    <div className="toast" role="status" key={seq}>
      <span>{notice.text}</span>
      {notice.action && (
        <button className="toast-undo" onClick={notice.action.run}>
          {notice.action.label}
        </button>
      )}
      <button className="ghost icon" aria-label="Dismiss" onClick={dismissNotice}>
        <Icon name="close" />
      </button>
    </div>
  );
}
