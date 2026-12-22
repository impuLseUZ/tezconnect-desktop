import { useSyncExternalStore } from "react";
import { create } from "zustand";
import { toast } from "sonner";
import i18n from "@/i18n";
import { formatRemoteId } from "@/lib/format";
import { viewerConnection } from "@/lib/viewerConnection";
import { filesService } from "@/services/files";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import type { HostStats, SessionSnapshot, TransfersUpdate, Transfer } from "@/types";

interface SessionState {
  /** Running session, or the last one that ended (until dismissed). */
  snapshot: SessionSnapshot | null;
  hostStats: HostStats | null;
  /** Host: files sent and received in the current session. */
  hostTransfers: Transfer[];
  load: () => Promise<void>;
  apply: (snapshot: SessionSnapshot) => void;
  setHostStats: (stats: HostStats) => void;
  setHostTransfers: (update: TransfersUpdate) => void;
  /** Forgets an ended session so the UI stops showing it. */
  dismiss: () => void;
}

export const useSessionStore = create<SessionState>((set, get) => ({
  snapshot: null,
  hostStats: null,
  hostTransfers: [],
  load: async () => {
    try {
      const snapshot = await sessionService.current();
      // An ended session from before this window loaded is not interesting.
      set({ snapshot: snapshot && snapshot.phase !== "ended" ? snapshot : null });
      if (snapshot && viewerConnection.lostByReload(snapshot)) {
        // This page is new, and the video connection died with the old one. End the
        // session now, so the person can connect again instead of watching a black screen.
        // Shown at once: this page may not be listening for session events yet.
        set({ snapshot: { ...snapshot, phase: "ended", end: { kind: "connectionLost" } } });
        await sessionService.reportViewer(snapshot.id, {
          state: "failed",
          reason: "connectionLost",
          message: "the window was reloaded",
        });
        return;
      }
      viewerConnection.sync(get().snapshot);
    } catch {
      // Sessions are optional for the rest of the UI; leave it empty.
    }
  },
  apply: (snapshot) => {
    const previous = get().snapshot;
    const sameSession = previous?.id === snapshot.id;
    if (sameSession && previous.role === "host" && previous.phase === "active" && snapshot.phase === "ended") {
      // The banner disappears; say why.
      const who = snapshot.peer.name ?? formatRemoteId(snapshot.peer.remoteId);
      toast(snapshot.end?.kind === "remoteEnded" ? i18n.t("session.host.endedBy", { who }) : i18n.t("session.host.ended"));
    }
    set({
      snapshot,
      hostStats: sameSession && snapshot.phase !== "ended" ? get().hostStats : null,
      hostTransfers: sameSession ? get().hostTransfers : [],
    });
    viewerConnection.sync(snapshot);
  },
  setHostStats: (stats) => {
    if (get().snapshot?.id === stats.sessionId) set({ hostStats: stats });
  },
  setHostTransfers: ({ sessionId, transfers }) => {
    if (get().snapshot?.id !== sessionId) return;
    const before = new Map(get().hostTransfers.map((t) => [t.key, t.state]));
    set({ hostTransfers: transfers });
    for (const t of transfers) {
      if (!t.incoming || t.state !== "done" || !t.path || before.get(t.key) === "done") continue;
      const path = t.path;
      toast.success(i18n.t("session.files.received", { name: t.name }), {
        id: `file-${t.key}`,
        action: {
          label: i18n.t("session.files.show"),
          onClick: () => void filesService.reveal(path).catch((e: unknown) => toast.error(errorMessage(e))),
        },
      });
    }
  },
  dismiss: () => {
    if (get().snapshot?.phase === "ended") set({ snapshot: null, hostStats: null, hostTransfers: [] });
  },
}));

export const isLive = (s: SessionSnapshot | null): s is SessionSnapshot => !!s && s.phase !== "ended";

/** Live video stream and receive statistics of the current outgoing session. */
export function useViewerConnection() {
  return useSyncExternalStore(viewerConnection.subscribe, viewerConnection.getState);
}
