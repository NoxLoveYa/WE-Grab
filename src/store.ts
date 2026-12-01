import { create } from "zustand";

// Placeholder store for the scaffold step: just enough state for the title bar and the toast.
// Step 10 replaces it with the real store (settings, desktop, job, preview).

export type Notice = { text: string; action?: { label: string; run: () => void } };

interface State {
  running: boolean;
  phase: "idle" | "capturing" | "encoding" | "saving";
  kind: "still" | "clip";
  durationS: number;
  livePreview: boolean;
  openWhenDone: boolean;
  notice: Notice | null;
  noticeSeq: number;
  aboutOpen: boolean;
  setLivePreview: (on: boolean) => void;
  setOpenWhenDone: (on: boolean) => void;
  setAbout: (open: boolean) => void;
  say: (text: string, action?: Notice["action"]) => void;
  dismissNotice: () => void;
  toggleRun: () => void;
}

export const useStore = create<State>((set, get) => ({
  running: false,
  phase: "idle",
  kind: "clip",
  durationS: 10,
  livePreview: true,
  openWhenDone: true,
  notice: null,
  noticeSeq: 0,
  aboutOpen: false,
  setLivePreview: (livePreview) => set({ livePreview }),
  setOpenWhenDone: (openWhenDone) => set({ openWhenDone }),
  setAbout: (aboutOpen) => set({ aboutOpen }),
  say: (text, action) => set((s) => ({ notice: { text, action }, noticeSeq: s.noticeSeq + 1 })),
  dismissNotice: () => set({ notice: null }),
  toggleRun: () => get().say("Capture isn't wired up yet."),
}));
