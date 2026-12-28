import { NativePeerConnection, type NativePicture } from "./nativePeer";
import type { AccessRefusal, ConnectionType, IceServer, SharedMonitor, WebCandidate } from "@/types";

/**
 * Viewer side of the WebRTC connection, running on WebView2's own RTCPeerConnection so
 * H.264 is decoded in hardware and frames never cross IPC. Where the WebView has no WebRTC
 * (Linux), {@link NativePeerConnection} takes its place. Signaling (offer/answer)
 * goes through the Rust core; this class only answers the host's offer, exposes the
 * incoming video stream and measures what arrives.
 *
 * Through the server it trickles: the answer goes out at once and candidates follow
 * (`onCandidate`), the host's late candidates are added as they arrive, and a new offer
 * (ICE restart) is answered again. On the LAN the answer waits for gathering instead.
 */

export interface ViewerStats {
  fps: number;
  width: number;
  height: number;
  bitrateKbps: number;
  rttMs: number | null;
  lossPercent: number;
  jitterMs: number | null;
  /** Average time a frame waits in the jitter buffer. */
  bufferMs: number | null;
  decoder: string | null;
  framesDropped: number;
}

export interface ViewerPeerHandlers {
  onStream: (stream: MediaStream | NativePicture) => void;
  onState: (state: RTCPeerConnectionState) => void;
  onStats: (stats: ViewerStats) => void;
  /** Trickle mode: a gathered candidate, `null` once gathering is complete. */
  onCandidate?: (candidate: WebCandidate | null) => void;
  /** The host allowed (`true`) or withdrew mouse and keyboard control. */
  onControl?: (allowed: boolean) => void;
  /** Windows on the host refused the input sent (lock screen, UAC, elevated window, RDP). */
  onInputRefused?: () => void;
  /**
   * The host introduced itself: its Tez Connect version, whether it is a Mac, whether
   * it shares copied text and whether it takes files.
   */
  onPeerHello?: (app: string, macHost: boolean, clipboard: boolean, files: boolean) => void;
  /** Text the host copied. */
  onClipboard?: (text: string) => void;
  /** The host's monitors and which one is shown (hosts without the choice send none). */
  onMonitors?: (list: SharedMonitor[], current: number | null) => void;
  /** The request is still open there; its access password would open it. */
  onPasswordWanted?: (question: PasswordQuestion) => void;
  /** The password was right, or the person there allowed the connection. */
  onAccessGranted?: () => void;
  onAccessRefused?: (reason: AccessRefusal) => void;
  /** The host's `files` channel opened (binary messages arrive as ArrayBuffer). */
  onFilesChannel?: (channel: RTCDataChannel) => void;
}

/** Label of the host's data channel for remote control. */
const INPUT_CHANNEL = "input";
/** Label of the host's data channel for files (src-tauri/src/files `FILES_CHANNEL`). */
const FILES_CHANNEL = "files";
/** Input waiting in the channel beyond this is dropped (a stalled path), not queued. */
const INPUT_BUFFER_LIMIT = 64 * 1024;

export interface ViewerPeerOptions {
  /** STUN/TURN from the Tez Connect server; none on the LAN. */
  iceServers?: IceServer[] | null;
  /** Send candidates separately instead of waiting for them before answering. */
  trickle?: boolean;
  /** Test switch: relayed paths only (`iceTransportPolicy: "relay"`). */
  relayOnly?: boolean;
  /** Sent to the host when the `input` channel opens: this build's version and features. */
  hello?: () => Promise<{ app: string; features: string[] }>;
}

/** On the LAN only host candidates are needed; they are ready almost at once. */
const GATHER_TIMEOUT_LAN_MS = 2500;
/** Through the server, public (STUN) and relay (TURN) candidates take longer to gather. */
const GATHER_TIMEOUT_SERVER_MS = 5000;
const STATS_INTERVAL_MS = 1000;

type Stat = Record<string, unknown>;

/**
 * "relay" if either end of the selected candidate pair is a TURN relay, otherwise
 * "direct" (server docs §7.4); "unknown" while no pair is selected.
 */
export function connectionTypeOf(stats: Iterable<Stat>): ConnectionType {
  const byId = new Map<string, Stat>();
  let pairId: string | null = null;
  for (const s of stats) {
    if (typeof s.id === "string") byId.set(s.id, s);
    if (s.type === "transport" && typeof s.selectedCandidatePairId === "string") pairId = s.selectedCandidatePairId;
  }
  // Older engines mark the selected pair instead of the transport.
  const pair =
    (pairId ? byId.get(pairId) : undefined) ??
    [...byId.values()].find((s) => s.type === "candidate-pair" && s.selected === true && s.state === "succeeded");
  if (!pair) return "unknown";
  const local = byId.get(String(pair.localCandidateId));
  const remote = byId.get(String(pair.remoteCandidateId));
  if (!local || !remote) return "unknown";
  return local.candidateType === "relay" || remote.candidateType === "relay" ? "relay" : "direct";
}

/**
 * Chromium hides local addresses behind random `*.local` mDNS names. The host cannot
 * resolve them; it learns the viewer's real address from the ICE checks instead
 * (peer-reflexive candidates), so these lines are dropped from the answer.
 */
export function stripHiddenCandidates(sdp: string): string {
  return sdp
    .split(/\r\n/)
    .filter((line) => !(line.startsWith("a=candidate:") && isHiddenCandidate(line)))
    .join("\r\n");
}

/** Whether a candidate line hides its address behind an mDNS `*.local` name. */
export function isHiddenCandidate(line: string): boolean {
  return /\s[0-9a-f-]+\.local\s/i.test(line);
}

/** The host's question for its access password; each is good for one answer. */
export interface PasswordQuestion {
  salt: string;
  nonce: string;
  /** The last answer was not right. */
  wrong: boolean;
  /** Attempts left. */
  left: number;
}

export type HostMessage =
  | { t: "passwordWanted"; question: PasswordQuestion }
  | { t: "accessGranted" }
  | { t: "accessRefused"; reason: AccessRefusal }
  | { t: "control"; allowed: boolean }
  | { t: "inputRefused" }
  | { t: "hello"; app: string; macHost: boolean; clipboard: boolean; files: boolean }
  | { t: "clipboard"; text: string }
  | { t: "monitors"; list: SharedMonitor[]; current: number | null };

/** Hello feature of a Mac host (src-tauri/src/input/protocol.rs `MAC_HOST_FEATURE`). */
const MAC_HOST_FEATURE = "macHost";
/** Hello feature: copied text is shared (`CLIPBOARD_FEATURE`). */
const CLIPBOARD_FEATURE = "clipboard";
/** Hello feature: files are sent and taken (src-tauri/src/files `FILES_FEATURE`). */
export const FILES_FEATURE = "files";
/** Longest clipboard text, in UTF-8 bytes (src-tauri/src/clipboard `MAX_TEXT_BYTES`). */
export const MAX_CLIPBOARD_TEXT_BYTES = 64 * 1024;
/** Longest clipboard message (`MAX_CLIPBOARD_MESSAGE_BYTES`). */
export const MAX_CLIPBOARD_MESSAGE_BYTES = 240 * 1024;

/** Monitors a host lists at most (`MAX_MONITORS`). */
const MAX_MONITORS = 16;

const utf8 = new TextEncoder();

function parseMonitors(list: unknown, current: unknown): HostMessage | null {
  if (!Array.isArray(list) || list.length > MAX_MONITORS) return null;
  const size = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v) && v > 0 && v <= 65_535;
  const monitors: SharedMonitor[] = [];
  for (const item of list as unknown[]) {
    const m = (item ?? {}) as Record<string, unknown>;
    if (!size(m.width) || !size(m.height) || typeof m.primary !== "boolean") return null;
    monitors.push({ width: m.width, height: m.height, primary: m.primary });
  }
  const shown = typeof current === "number" && Number.isInteger(current) && current >= 0 && current < monitors.length;
  return { t: "monitors", list: monitors, current: shown ? current : null };
}

function parsePasswordQuestion(m: Record<string, unknown>): HostMessage | null {
  const { salt, nonce, wrong, left } = m;
  const hex = (v: unknown, bytes: number): v is string => typeof v === "string" && v.length === bytes * 2 && /^[0-9a-f]+$/i.test(v);
  if (!hex(salt, 16) || !hex(nonce, 32) || typeof wrong !== "boolean" || typeof left !== "number") return null;
  return { t: "passwordWanted", question: { salt, nonce, wrong, left } };
}

const REFUSALS: readonly unknown[] = ["declined", "timeout", "wrongPassword"] satisfies AccessRefusal[];

/** Whether text may go into the clipboard: not empty, not too long, no NUL. */
export function isClipboardText(text: string): boolean {
  return text.length > 0 && !text.includes("\0") && utf8.encode(text).length <= MAX_CLIPBOARD_TEXT_BYTES;
}

/** A message from the host on the `input` channel; null for anything unknown. */
export function parseHostMessage(text: string): HostMessage | null {
  try {
    const m = JSON.parse(text) as { t?: unknown; allowed?: unknown; text?: unknown };
    if (m.t === "control" && typeof m.allowed === "boolean") return { t: "control", allowed: m.allowed };
    if (m.t === "inputRefused") return { t: "inputRefused" };
    if (m.t === "clipboard" && typeof m.text === "string" && isClipboardText(m.text)) return { t: "clipboard", text: m.text };
    if (m.t === "monitors") {
      const { list, current } = m as { list?: unknown; current?: unknown };
      return parseMonitors(list, current);
    }
    if (m.t === "passwordWanted") return parsePasswordQuestion(m as Record<string, unknown>);
    if (m.t === "accessGranted") return { t: "accessGranted" };
    if (m.t === "accessRefused") {
      const { reason } = m as { reason?: unknown };
      return { t: "accessRefused", reason: REFUSALS.includes(reason) ? (reason as AccessRefusal) : "declined" };
    }
    const { app, features } = m as { app?: unknown; features?: unknown };
    if (m.t === "hello" && typeof app === "string" && /^[0-9A-Za-z.+-]{1,32}$/.test(app)) {
      const has = (f: string) => Array.isArray(features) && features.includes(f);
      return { t: "hello", app, macHost: has(MAC_HOST_FEATURE), clipboard: has(CLIPBOARD_FEATURE), files: has(FILES_FEATURE) };
    }
    return null;
  } catch {
    return null;
  }
}

function waitForGathering(pc: RTCPeerConnection, timeoutMs: number): Promise<void> {
  if (pc.iceGatheringState === "complete") return Promise.resolve();
  return new Promise((resolve) => {
    const done = () => {
      pc.removeEventListener("icegatheringstatechange", onChange);
      clearTimeout(timer);
      resolve();
    };
    const onChange = () => {
      if (pc.iceGatheringState === "complete") done();
    };
    const timer = setTimeout(done, timeoutMs);
    pc.addEventListener("icegatheringstatechange", onChange);
  });
}

interface InboundSample {
  timestamp: number;
  bytes: number;
  packetsLost: number;
  packetsReceived: number;
  jitterBufferDelay: number;
  jitterBufferEmitted: number;
}

export class ViewerPeer {
  private readonly pc: RTCPeerConnection;
  private statsTimer: ReturnType<typeof setInterval> | null = null;
  private previous: InboundSample | null = null;
  private closed = false;

  private readonly gatherTimeoutMs: number;
  private readonly trickle: boolean;
  /** Host candidates that arrived before its offer was applied. */
  private pendingRemote: WebCandidate[] = [];
  private applyingOffer = false;
  /** The host's `input` channel, once it has opened. */
  private input: RTCDataChannel | null = null;

  /**
   * `iceServers` come from the Tez Connect server for sessions through it; on the LAN
   * there are none and the host's candidates in the offer are enough.
   */
  constructor(
    private readonly handlers: ViewerPeerHandlers,
    options: ViewerPeerOptions = {},
  ) {
    const iceServers = options.iceServers ?? [];
    this.trickle = options.trickle ?? false;
    this.gatherTimeoutMs = iceServers.length ? GATHER_TIMEOUT_SERVER_MS : GATHER_TIMEOUT_LAN_MS;
    const config: RTCConfiguration = {
      iceServers,
      bundlePolicy: "max-bundle",
      iceTransportPolicy: options.relayOnly ? "relay" : "all",
    };
    this.pc =
      typeof RTCPeerConnection === "undefined"
        ? (new NativePeerConnection(config, this.trickle) as unknown as RTCPeerConnection)
        : new RTCPeerConnection(config);
    this.pc.addEventListener("icecandidate", (event) => {
      if (this.closed || !this.trickle) return;
      const c = event.candidate;
      if (!c) {
        handlers.onCandidate?.(null);
        return;
      }
      // Empty (end-of-generation) and mDNS-hidden candidates mean nothing to the host.
      if (!c.candidate || isHiddenCandidate(c.candidate)) return;
      handlers.onCandidate?.({
        candidate: c.candidate,
        sdpMid: c.sdpMid,
        sdpMLineIndex: c.sdpMLineIndex,
        usernameFragment: c.usernameFragment,
      });
    });
    this.pc.addEventListener("track", (event) => {
      const receiver = event.receiver as RTCRtpReceiver & { jitterBufferTarget?: number | null; playoutDelayHint?: number };
      // Remote desktop favours latency over smoothness: play frames as soon as possible.
      try {
        receiver.jitterBufferTarget = 0;
      } catch {
        receiver.playoutDelayHint = 0;
      }
      const stream = event.streams[0] ?? new MediaStream([event.track]);
      handlers.onStream(stream);
    });
    this.pc.addEventListener("connectionstatechange", () => {
      if (!this.closed) handlers.onState(this.pc.connectionState);
    });
    this.pc.addEventListener("datachannel", (event) => {
      const channel = event.channel;
      if (channel.label === FILES_CHANNEL) {
        channel.binaryType = "arraybuffer";
        handlers.onFilesChannel?.(channel);
        return;
      }
      if (channel.label !== INPUT_CHANNEL) return;
      this.input = channel;
      const hello = options.hello;
      if (hello) {
        const sendHello = () =>
          void hello()
            .then(({ app, features }) => this.sendInput({ t: "hello", app, features }))
            .catch(() => undefined);
        if (channel.readyState === "open") sendHello();
        else channel.addEventListener("open", sendHello, { once: true });
      }
      channel.addEventListener("message", (e) => {
        if (this.closed || typeof e.data !== "string") return;
        const message = parseHostMessage(e.data);
        if (message?.t === "control") handlers.onControl?.(message.allowed);
        else if (message?.t === "inputRefused") handlers.onInputRefused?.();
        else if (message?.t === "hello") handlers.onPeerHello?.(message.app, message.macHost, message.clipboard, message.files);
        else if (message?.t === "clipboard") handlers.onClipboard?.(message.text);
        else if (message?.t === "monitors") handlers.onMonitors?.(message.list, message.current);
        else if (message?.t === "passwordWanted") handlers.onPasswordWanted?.(message.question);
        else if (message?.t === "accessGranted") handlers.onAccessGranted?.();
        else if (message?.t === "accessRefused") handlers.onAccessRefused?.(message.reason);
      });
      channel.addEventListener("close", () => {
        if (this.input === channel) this.input = null;
        if (!this.closed) handlers.onControl?.(false);
      });
    });
  }

  /** Sends one remote-control message; dropped when the channel is not ready. */
  sendInput(message: object): void {
    const channel = this.input;
    if (!channel || channel.readyState !== "open" || channel.bufferedAmount > INPUT_BUFFER_LIMIT) return;
    try {
      channel.send(JSON.stringify(message));
    } catch {
      // Closing under us: nothing to deliver it to.
    }
  }

  /**
   * Applies the host's offer (the first one or an ICE restart) and returns the answer
   * SDP to send back.
   */
  async answer(offerSdp: string): Promise<string> {
    // Candidates of this offer's generation may arrive while it is being applied.
    this.applyingOffer = true;
    try {
      await this.pc.setRemoteDescription({ type: "offer", sdp: offerSdp });
    } finally {
      this.applyingOffer = false;
    }
    const early = this.pendingRemote;
    this.pendingRemote = [];
    for (const c of early) await this.applyRemote(c);
    const answer = await this.pc.createAnswer();
    await this.pc.setLocalDescription(answer);
    if (!this.trickle) await waitForGathering(this.pc, this.gatherTimeoutMs);
    const sdp = this.pc.localDescription?.sdp ?? answer.sdp ?? "";
    this.statsTimer ??= setInterval(() => void this.collectStats(), STATS_INTERVAL_MS);
    return stripHiddenCandidates(sdp);
  }

  /** A candidate the host trickled; kept until its offer has been applied. */
  async addRemoteCandidate(candidate: WebCandidate): Promise<void> {
    if (!this.pc.remoteDescription || this.applyingOffer) {
      this.pendingRemote.push(candidate);
      return;
    }
    await this.applyRemote(candidate);
  }

  /** New STUN/TURN credentials (renewal); used by the next gathering (ICE restart). */
  setIceServers(iceServers: IceServer[]): void {
    try {
      this.pc.setConfiguration({ ...this.pc.getConfiguration(), iceServers });
    } catch {
      // A closed connection or an engine without setConfiguration: nothing to update.
    }
  }

  private async applyRemote(candidate: WebCandidate): Promise<void> {
    try {
      await this.pc.addIceCandidate(candidate);
    } catch {
      // A candidate of an earlier ICE generation, or one the engine cannot use.
    }
  }

  get connectionState(): RTCPeerConnectionState {
    return this.pc.connectionState;
  }

  /** Whether the connection runs directly or through a TURN relay. */
  async connectionType(): Promise<ConnectionType> {
    try {
      const report = await this.pc.getStats();
      return connectionTypeOf(report.values() as Iterable<Stat>);
    } catch {
      return "unknown";
    }
  }

  close(): void {
    this.closed = true;
    if (this.statsTimer) clearInterval(this.statsTimer);
    this.statsTimer = null;
    this.pc.close();
  }

  private async collectStats(): Promise<void> {
    if (this.closed) return;
    let report: RTCStatsReport;
    try {
      report = await this.pc.getStats();
    } catch {
      return;
    }
    let inbound: Record<string, unknown> | null = null;
    let pair: Record<string, unknown> | null = null;
    let transportPairId: string | null = null;
    report.forEach((s: Record<string, unknown>) => {
      if (s.type === "inbound-rtp" && s.kind === "video") inbound = s;
      if (s.type === "transport" && typeof s.selectedCandidatePairId === "string") transportPairId = s.selectedCandidatePairId;
    });
    if (transportPairId) pair = (report.get(transportPairId) as Record<string, unknown> | undefined) ?? null;
    if (!inbound) return;

    const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
    const i = inbound as Record<string, unknown>;
    const sample: InboundSample = {
      timestamp: num(i.timestamp),
      bytes: num(i.bytesReceived),
      packetsLost: num(i.packetsLost),
      packetsReceived: num(i.packetsReceived),
      jitterBufferDelay: num(i.jitterBufferDelay),
      jitterBufferEmitted: num(i.jitterBufferEmittedCount),
    };
    const prev = this.previous;
    this.previous = sample;

    let bitrateKbps = 0;
    let lossPercent = 0;
    let bufferMs: number | null = null;
    if (prev && sample.timestamp > prev.timestamp) {
      const seconds = (sample.timestamp - prev.timestamp) / 1000;
      bitrateKbps = ((sample.bytes - prev.bytes) * 8) / 1000 / seconds;
      const lost = sample.packetsLost - prev.packetsLost;
      const received = sample.packetsReceived - prev.packetsReceived;
      lossPercent = lost + received > 0 ? (Math.max(0, lost) / (lost + received)) * 100 : 0;
      const emitted = sample.jitterBufferEmitted - prev.jitterBufferEmitted;
      if (emitted > 0) bufferMs = ((sample.jitterBufferDelay - prev.jitterBufferDelay) / emitted) * 1000;
    }
    const rtt = pair ? (pair as Record<string, unknown>).currentRoundTripTime : undefined;

    this.handlers.onStats({
      fps: num(i.framesPerSecond),
      width: num(i.frameWidth),
      height: num(i.frameHeight),
      bitrateKbps: Math.max(0, bitrateKbps),
      rttMs: typeof rtt === "number" ? rtt * 1000 : null,
      lossPercent,
      jitterMs: typeof i.jitter === "number" ? i.jitter * 1000 : null,
      bufferMs,
      decoder: typeof i.decoderImplementation === "string" ? i.decoderImplementation : null,
      framesDropped: num(i.framesDropped),
    });
  }
}
