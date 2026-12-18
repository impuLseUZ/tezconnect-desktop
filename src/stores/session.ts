import { useSyncExternalStore } from "react";
import { create } from "zustand";
import { toast } from "sonner";
import i18n from "@/i18n";
import { formatRemoteId } from "@/lib/format";
import { viewerConnection } from "@/lib/viewerConnection";
import { sessionService } from "@/services/session";
import type { HostStats, SessionSnapshot } from "@/types";

interface SessionState {
  /** Running session, or the last one that ended (until dismissed). */
  snapshot: SessionSnapshot | null;
  hostStats: HostStats | null;
  load: () => Promise<void>;
  apply: (snapshot: SessionSnapshot) => void;
  setHostStats: (stats: HostStats) => void;
  /** Forgets an ended session so the UI stops showing it. */
  dismiss: () => void;
}

export const useSessionStore = create<SessionState>((set, get) => ({
  snapshot: null,
  hostStats: null,
  load: async () => {
    try {
      const snapshot = await sessionService.current();
      // An ended session from before this window loaded is not interesting.
      set({ snapshot: snapshot && snapshot.phase !== "ended" ? snapshot : null });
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
    });
    viewerConnection.sync(snapshot);
  },
  setHostStats: (stats) => {
    if (get().snapshot?.id === stats.sessionId) set({ hostStats: stats });
  },
  dismiss: () => {
    if (get().snapshot?.phase === "ended") set({ snapshot: null, hostStats: null });
  },
}));

export const isLive = (s: SessionSnapshot | null): s is SessionSnapshot => !!s && s.phase !== "ended";

/** Live video stream and receive statistics of the current outgoing session. */
export function useViewerConnection() {
  return useSyncExternalStore(viewerConnection.subscribe, viewerConnection.getState);
}
