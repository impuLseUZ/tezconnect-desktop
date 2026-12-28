import type { NativePicture } from "@/lib/nativePeer";
import { FileTransfers, type Outgoing } from "@/lib/fileTransfer";
import { FILES_FEATURE, MAX_CLIPBOARD_MESSAGE_BYTES, ViewerPeer, type PasswordQuestion, type ViewerStats } from "@/lib/viewerPeer";
import { MinuteSummary } from "@/lib/minuteSummary";
import { appVersion, FEATURES } from "@/lib/version";
import { accessService } from "@/services/access";
import { appService } from "@/services/app";
import { clipboardService, type Copied } from "@/services/clipboard";
import { filesService } from "@/services/files";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import { useSettingsStore } from "@/stores/settings";
import type { InputMessage } from "@/lib/remoteInput";
import type { RemoteCandidate, SessionSnapshot, SharedMonitor, Transfer, ViewerFailure, WebCandidate } from "@/types";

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
  /** A {@link NativePicture} where the WebView has no WebRTC (Linux). */
  stream: MediaStream | NativePicture | null;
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
  /** The host shares copied text (from its hello). */
  peerClipboard: boolean;
  /** Counts copies here too long to send to the host (0 = none). */
  clipboardTooLarge: number;
  /** The host takes files (from its hello). */
  peerFiles: boolean;
  /** Files can go both ways now: control allowed, both sides take files, channel open. */
  filesAllowed: boolean;
  /** Files sent and received in this session. */
  transfers: Transfer[];
  /** The last file from the host that was saved here. */
  lastSaved: Transfer | null;
  /** The host's monitors (empty until it lists them; older hosts never do). */
  monitors: SharedMonitor[];
  /** Which of `monitors` is shown. */
  monitor: number | null;
  /** The host waits for its access password (or for the person there); null otherwise. */
  password: PasswordQuestion | null;
  /** The password entered is being checked. */
  passwordChecking: boolean;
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
  peerClipboard: false,
  clipboardTooLarge: 0,
  peerFiles: false,
  filesAllowed: false,
  transfers: [],
  lastSaved: null,
  monitors: [],
  monitor: null,
  password: null,
  passwordChecking: false,
};

/** This computer's "file transfer" setting. */
const shareFiles = () => useSettingsStore.getState().settings?.shareFiles ?? true;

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
  /** Copied text is shared both ways (asked of Rust; the setting may keep it off). */
  private clipboardWanted = false;
  private clipboardOn = false;
  private copiedSubscribed = false;
  /** Files on the host's `files` channel, once it opened. */
  private files: FileTransfers | null = null;
  private filesOpen = false;

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getState = () => this.state;

  /** Remote control: one input message for the host (dropped if control is not allowed). */
  sendInput = (message: InputMessage) => {
    if (this.state.controlAllowed) this.peer?.sendInput(message);
  };

  /** Asks the host to show another of its monitors; it answers with the new `monitor`. */
  showMonitor = (index: number) => {
    if (index < this.state.monitors.length) this.sendInput({ t: "monitor", index });
  };

  /**
   * Answers the host's question. The password goes to the Rust core, which makes a proof
   * of it; only that proof is sent. Rejects if it could not be made.
   */
  submitPassword = async (password: string) => {
    const { sessionId, password: question, passwordChecking } = this.state;
    const peer = this.peer;
    if (!sessionId || !question || !peer || passwordChecking) return;
    this.set({ passwordChecking: true });
    try {
      const proof = await accessService.prove(sessionId, password, question.salt, question.nonce);
      if (this.peer === peer) peer.sendInput({ t: "password", proof });
    } catch (e) {
      if (this.peer === peer) this.set({ passwordChecking: false });
      throw e;
    }
  };

  /** Files picked or dropped here, for the host (ignored while transfer is off). */
  sendFiles = (files: Outgoing[]) => {
    if (this.state.filesAllowed) this.files?.send(files);
  };

  /** Stops one file. */
  cancelFile = (key: string) => {
    this.files?.cancel(key);
  };

  /** A session that is already running, but whose connection this page does not hold. */
  lostByReload(snapshot: SessionSnapshot): boolean {
    return snapshot.role === "viewer" && snapshot.phase === "active" && this.state.sessionId !== snapshot.id;
  }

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
    this.updateClipboard();
    const filesAllowed =
      this.filesOpen && this.state.sessionId !== null && this.state.controlAllowed && this.state.peerFiles && shareFiles();
    if (filesAllowed !== this.state.filesAllowed) {
      this.state = { ...this.state, filesAllowed };
      this.files?.setAllowed(filesAllowed);
      void appService.logEvent(`viewer UI: file transfer ${filesAllowed ? "possible" : "off"}`);
    }
    this.listeners.forEach((l) => l());
  }

  /** The host's `files` channel opened. */
  private openFiles(sessionId: string, channel: RTCDataChannel) {
    if (this.state.sessionId !== sessionId) return;
    this.files?.dispose();
    const files = new FileTransfers(
      channel,
      {
        start: (name, size) => filesService.receiveStart(name, size),
        write: (id, bytes) => filesService.receiveWrite(id, bytes),
        finish: (id) => filesService.receiveFinish(id),
        abort: (id) => filesService.receiveAbort(id),
      },
      (transfers) => {
        if (this.files === files) this.set({ transfers });
      },
      (saved) => {
        if (this.files === files) this.set({ lastSaved: saved });
      },
    );
    channel.addEventListener("message", (e: MessageEvent<string | ArrayBuffer>) => files.onMessage(e.data));
    channel.addEventListener("close", () => {
      if (this.files !== files) return;
      this.filesOpen = false;
      this.set({});
    });
    this.files = files;
    this.filesOpen = channel.readyState === "open";
    if (!this.filesOpen) {
      channel.addEventListener(
        "open",
        () => {
          if (this.files !== files) return;
          this.filesOpen = true;
          this.set({});
        },
        { once: true },
      );
    }
    this.set({});
  }

  /** Shares copied text while the host allows control and shares it too. */
  private updateClipboard() {
    const want = this.state.sessionId !== null && this.state.controlAllowed && this.state.peerClipboard;
    if (want === this.clipboardWanted) return;
    this.clipboardWanted = want;
    if (want) this.listenForCopies();
    void clipboardService
      .setSharing(want)
      .then((on) => {
        // A later call may have changed the wish meanwhile.
        this.clipboardOn = on && this.clipboardWanted;
      })
      .catch((e) => {
        this.clipboardOn = false;
        void appService.logEvent(`viewer UI: cannot share the clipboard: ${errorMessage(e)}`);
      });
    if (!want) this.clipboardOn = false;
  }

  private listenForCopies() {
    if (this.copiedSubscribed) return;
    this.copiedSubscribed = true;
    void clipboardService
      .onCopied((copied) => this.onCopied(copied))
      .catch(() => {
        this.copiedSubscribed = false;
      });
  }

  /** Something was copied here: text goes to the host. */
  private onCopied(copied: Copied) {
    if (!this.clipboardOn) return;
    if (copied.kind === "text") {
      const message: InputMessage = { t: "clipboard", text: copied.text };
      if (new TextEncoder().encode(JSON.stringify(message)).length <= MAX_CLIPBOARD_MESSAGE_BYTES) {
        this.sendInput(message);
        return;
      }
    }
    this.set({ clipboardTooLarge: this.state.clipboardTooLarge + 1 });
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
          onPeerHello: (app, macHost, peerClipboard, peerFiles) => {
            if (this.state.sessionId !== sessionId) return;
            const s = this.state;
            if (s.peerVersion === app && s.peerMac === macHost && s.peerClipboard === peerClipboard && s.peerFiles === peerFiles) return;
            this.set({ peerVersion: app, peerMac: macHost, peerClipboard, peerFiles });
            void appService.logEvent(`viewer UI: host version ${app}${macHost ? " (Mac)" : ""}`);
          },
          onFilesChannel: (channel) => this.openFiles(sessionId, channel),
          onClipboard: (text) => {
            if (this.state.sessionId !== sessionId || !this.clipboardOn) return;
            void clipboardService.write(text).catch(() => undefined);
          },
          onMonitors: (monitors, monitor) => {
            if (this.state.sessionId === sessionId) this.set({ monitors, monitor });
          },
          onPasswordWanted: (password) => {
            if (this.state.sessionId === sessionId) this.set({ password, passwordChecking: false });
          },
          onAccessGranted: () => {
            if (this.state.sessionId === sessionId) this.set({ password: null, passwordChecking: false });
          },
          onAccessRefused: (reason) => this.fail(sessionId, reason, "the host refused the request"),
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
          hello: async () => ({ app: await appVersion(), features: shareFiles() ? [...FEATURES, FILES_FEATURE] : FEATURES }),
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
    this.files?.dispose();
    this.files = null;
    this.filesOpen = false;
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
