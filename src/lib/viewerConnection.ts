import { ViewerPeer, type ViewerStats } from "@/lib/viewerPeer";
import { MinuteSummary } from "@/lib/minuteSummary";
import { appVersion, FEATURES } from "@/lib/version";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import type { InputMessage } from "@/lib/remoteInput";
import type { RemoteCandidate, SessionSnapshot, ViewerFailure, WebCandidate } from "@/types";

/** LAN: how long a dropped WebRTC path may take to recover before the session is lost. */
const RECOVERY_MS = 8000;
/**
 * Through the server the host restarts ICE when the path fails (up to twice, about 13 s
 * each, after a 10 s grace), so the viewer waits for that instead of giving up at once.
 */
const SERVER_RECOVERY_MS = 40_000;
/** Through the server: after "failed", how long a restart offer may take to arrive. */
const SERVER_RESTART_WAIT_MS = 16_000;

export interface ViewerConnectionState {
  sessionId: string | null;
  stream: MediaStream | null;
  stats: ViewerStats | null;
  rtcState: RTCPeerConnectionState | null;
  /** Whether the host allows mouse and keyboard control (false until it says so). */
  controlAllowed: boolean;
  /** Counts the host's reports that Windows refused the input (0 = none). */
  inputRefused: number;
  /** The host's Tez Connect version from its hello; null until it arrives. */
  peerVersion: string | null;
  /** The host is a Mac (from its hello): Ctrl here is sent as Cmd there. */
  peerMac: boolean;
}

const EMPTY: ViewerConnectionState = {
  sessionId: null,
  stream: null,
  stats: null,
  rtcState: null,
  controlAllowed: false,
  inputRefused: 0,
  peerVersion: null,
  peerMac: false,
};

/**
 * Owns the viewer's RTCPeerConnection for the current outgoing session, independent of
 * which page is shown. Driven by session snapshots from the Rust core: when an offer
 * arrives it answers (again for each ICE restart), trickles candidates both ways
 * through the server, then reports "connected"/"failed" back so Rust can track the
 * session.
 */
class ViewerConnection {
  private peer: ViewerPeer | null = null;
  private state: ViewerConnectionState = EMPTY;
  private listeners = new Set<() => void>();
  private reportedConnected = false;
  private recoveryTimer: ReturnType<typeof setTimeout> | null = null;
  private viaServer = false;
  /** The offer revision the current answer belongs to. */
  private answeredRevision = 0;
  private iceServersKey = "";
  /** Host candidates that arrived before the peer existed. */
  private early: RemoteCandidate[] = [];
  private candidatesSubscribed = false;
  /** One log line a minute about what arrives (for long checks). */
  private summary = new MinuteSummary();

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getState = () => this.state;

  /** Remote control: one input message for the host (dropped if control is not allowed). */
  sendInput = (message: InputMessage) => {
    if (this.state.controlAllowed) this.peer?.sendInput(message);
  };

  /** Called with every session snapshot. */
  sync(snapshot: SessionSnapshot | null) {
    this.listenForCandidates();
    const ours = snapshot && snapshot.role === "viewer" && snapshot.phase !== "ended";
    if (!ours) {
      if (this.state.sessionId) this.close();
      return;
    }
    if (this.state.sessionId && this.state.sessionId !== snapshot.id) this.close();
    if (!snapshot.offerSdp) return;
    if (this.state.sessionId !== snapshot.id) {
      void this.start(snapshot);
      return;
    }
    const iceKey = JSON.stringify(snapshot.iceServers ?? []);
    if (iceKey !== this.iceServersKey && snapshot.iceServers) {
      this.iceServersKey = iceKey;
      this.peer?.setIceServers(snapshot.iceServers);
    }
    if (snapshot.offerRevision > this.answeredRevision && this.peer) {
      // ICE restart: the host sent a new offer.
      this.clearRecovery();
      void this.answer(snapshot.id, this.peer, snapshot.offerSdp, snapshot.offerRevision);
    }
  }

  private listenForCandidates() {
    if (this.candidatesSubscribed) return;
    this.candidatesSubscribed = true;
    // Diagnostics: a hidden or covered window may answer late (see docs/ICE.md).
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", () => {
        if (this.state.sessionId) void appService.logEvent(`viewer UI: window ${windowState()}`);
      });
    }
    void sessionService
      .onRemoteCandidate((c) => this.onRemoteCandidate(c))
      .catch(() => {
        this.candidatesSubscribed = false;
      });
  }

  private onRemoteCandidate(c: RemoteCandidate) {
    if (this.peer && this.state.sessionId === c.sessionId) {
      void this.peer.addRemoteCandidate(c.candidate);
    } else {
      // The snapshot with the offer may still be on its way.
      this.early = [...this.early.filter((e) => e.sessionId === c.sessionId), c].slice(-64);
    }
  }

  private set(patch: Partial<ViewerConnectionState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((l) => l());
  }

  private async start(snapshot: SessionSnapshot) {
    const sessionId = snapshot.id;
    this.reportedConnected = false;
    this.summary.reset();
    this.viaServer = snapshot.viaServer;
    this.answeredRevision = 0;
    this.iceServersKey = JSON.stringify(snapshot.iceServers ?? []);
    this.set({ ...EMPTY, sessionId });
    let peer: ViewerPeer;
    try {
      peer = new ViewerPeer(
        {
          onStream: (stream) => this.set({ stream }),
          onStats: (stats) => {
            this.set({ stats });
            const line = this.summary.add(stats);
            if (line) void appService.logEvent(line);
          },
          onState: (rtcState) => this.onRtcState(sessionId, rtcState),
          onCandidate: (candidate) => this.sendCandidate(sessionId, candidate),
          onControl: (controlAllowed) => {
            if (this.state.sessionId === sessionId && this.state.controlAllowed !== controlAllowed) {
              this.set({ controlAllowed });
              void appService.logEvent(`viewer UI: the host ${controlAllowed ? "allowed" : "withdrew"} control`);
            }
          },
          onPeerHello: (app, macHost) => {
            if (this.state.sessionId !== sessionId) return;
            if (this.state.peerVersion === app && this.state.peerMac === macHost) return;
            this.set({ peerVersion: app, peerMac: macHost });
            void appService.logEvent(`viewer UI: host version ${app}${macHost ? " (Mac)" : ""}`);
          },
          onInputRefused: () => {
            if (this.state.sessionId !== sessionId) return;
            this.set({ inputRefused: this.state.inputRefused + 1 });
            void appService.logEvent("viewer UI: Windows on the host refused the input");
          },
        },
        {
          iceServers: snapshot.iceServers,
          trickle: snapshot.viaServer,
          relayOnly: snapshot.relayOnly,
          hello: async () => ({ app: await appVersion(), features: FEATURES }),
        },
      );
    } catch (e) {
      void appService.logEvent(`viewer UI: cannot create the video connection: ${errorMessage(e)}`);
      void sessionService
        .reportViewer(sessionId, { state: "failed", reason: "setup", message: errorMessage(e) })
        .catch(() => undefined);
      return;
    }
    this.peer = peer;
    const early = this.early.filter((e) => e.sessionId === sessionId);
    this.early = [];
    for (const c of early) void peer.addRemoteCandidate(c.candidate);
    await this.answer(sessionId, peer, snapshot.offerSdp ?? "", snapshot.offerRevision);
  }

  private async answer(sessionId: string, peer: ViewerPeer, offerSdp: string, revision: number) {
    this.answeredRevision = revision;
    // Timestamps from this side, to compare with the Rust lines around them: a gap
    // before "seen" means the offer reached the interface late, a long "took" means
    // WebView2 was slow to answer.
    const seenAt = new Date();
    void appService.logEvent(`viewer UI: offer seen revision=${revision} at=${seenAt.toISOString()} ${windowState()}`);
    try {
      const answer = await peer.answer(offerSdp);
      const took = Date.now() - seenAt.getTime();
      if (this.peer !== peer) {
        void appService.logEvent(`viewer UI: answer ready too late revision=${revision} took_ms=${took} ${windowState()}`);
        return;
      }
      void appService.logEvent(`viewer UI: answer ready revision=${revision} took_ms=${took} ${windowState()}`);
      await sessionService.sendAnswer(sessionId, answer);
    } catch (e) {
      if (this.peer !== peer) return;
      void appService.logEvent(`viewer UI: answering failed revision=${revision}: ${errorMessage(e)}`);
      void sessionService
        .reportViewer(sessionId, { state: "failed", reason: "setup", message: errorMessage(e) })
        .catch(() => undefined);
    }
  }

  private sendCandidate(sessionId: string, candidate: WebCandidate | null) {
    if (this.state.sessionId !== sessionId) return;
    const sent = candidate
      ? sessionService.sendCandidate(sessionId, candidate)
      : sessionService.sendCandidatesDone(sessionId);
    void sent.catch(() => undefined);
  }

  private onRtcState(sessionId: string, rtcState: RTCPeerConnectionState) {
    if (this.state.sessionId !== sessionId) return;
    this.set({ rtcState });
    if (rtcState === "connected") {
      this.clearRecovery();
      if (!this.reportedConnected && this.peer) {
        this.reportedConnected = true;
        const peer = this.peer;
        void peer
          .connectionType()
          .then((connectionType) => sessionService.reportViewer(sessionId, { state: "connected", connectionType }))
          .catch(() => undefined);
      }
    } else if (rtcState === "disconnected") {
      // Often recovers by itself (Wi-Fi hiccup); through the server the host may also
      // restart ICE. Give it time.
      this.clearRecovery();
      const wait = this.viaServer ? SERVER_RECOVERY_MS : RECOVERY_MS;
      this.recoveryTimer = setTimeout(() => this.fail(sessionId, "connectionLost", "ICE disconnected"), wait);
    } else if (rtcState === "failed") {
      const reason: ViewerFailure = this.reportedConnected ? "connectionLost" : "noDirectPath";
      if (this.viaServer) {
        // The host restarts ICE with a new offer; give up only if none comes.
        this.clearRecovery();
        this.recoveryTimer = setTimeout(() => this.fail(sessionId, reason, "ICE failed"), SERVER_RESTART_WAIT_MS);
      } else {
        this.fail(sessionId, reason, "ICE failed");
      }
    }
  }

  private fail(sessionId: string, reason: ViewerFailure, message: string) {
    this.clearRecovery();
    void sessionService.reportViewer(sessionId, { state: "failed", reason, message }).catch(() => undefined);
  }

  private clearRecovery() {
    if (this.recoveryTimer) clearTimeout(this.recoveryTimer);
    this.recoveryTimer = null;
  }

  private close() {
    this.clearRecovery();
    this.peer?.close();
    this.peer = null;
    this.answeredRevision = 0;
    this.set(EMPTY);
  }
}

/** For the log: whether the window is shown and focused. */
function windowState(): string {
  if (typeof document === "undefined") return "";
  return `visibility=${document.visibilityState} focus=${document.hasFocus()}`;
}

export const viewerConnection = new ViewerConnection();
