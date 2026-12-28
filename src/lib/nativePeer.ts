/**
 * Stands in for `RTCPeerConnection` where the WebView has none: WebKitGTK as Linux
 * distributions build it. The connection and the H.264 decoder run in the Rust core
 * (src-tauri/src/viewer); this is the part of the WebRTC interface that `ViewerPeer`
 * uses, so everything above it is the same on every system.
 */
import { Channel, invoke } from "@tauri-apps/api/core";
import { call } from "@/services/ipc";
import type { WebCandidate } from "@/types";

/** Events of the Rust side (`ViewerEvent`); bytes of files come as an `ArrayBuffer`. */
type NativeEvent =
  | { t: "candidate"; candidate: WebCandidate }
  | { t: "gatheringDone" }
  | { t: "state"; state: RTCPeerConnectionState; relayed: boolean }
  | { t: "channel"; label: string; open: boolean }
  | { t: "message"; label: string; text: string }
  | ({ t: "stats" } & NativeStats);

interface NativeStats {
  fps: number;
  width: number;
  height: number;
  bytesReceived: number;
  lossPercent: number;
  jitterMs: number | null;
  rttMs: number | null;
  framesDropped: number;
  decoder: string;
  relayed: boolean;
}

/** `FILES_CHANNEL` in src-tauri/src/files. */
const FILES_CHANNEL = "files";
/** Pause after a picture could not be fetched. */
const RETRY_MS = 200;

type Listener = (event: never) => void;

class Emitter {
  private readonly listeners = new Map<string, { fn: Listener; once: boolean }[]>();

  addEventListener(type: string, fn: Listener, options?: { once?: boolean }) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), { fn, once: options?.once ?? false }]);
  }

  removeEventListener(type: string, fn: Listener) {
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter((l) => l.fn !== fn));
  }

  protected emit(type: string, event: object = {}) {
    for (const l of this.listeners.get(type) ?? []) {
      if (l.once) this.removeEventListener(type, l.fn);
      l.fn(event as never);
    }
  }
}

type Data = string | ArrayBuffer | Uint8Array<ArrayBuffer>;

const utf8 = new TextEncoder();
const sizeOf = (data: Data) => (typeof data === "string" ? utf8.encode(data).length : data.byteLength);

/**
 * A data channel of the host. Calls into Rust may overtake one another, so there is one
 * at a time; input that piles up meanwhile goes together in the next one.
 */
export class NativeDataChannel extends Emitter {
  readyState: RTCDataChannelState = "connecting";
  binaryType: BinaryType = "arraybuffer";
  bufferedAmount = 0;
  bufferedAmountLowThreshold = 0;
  private queue: Data[] = [];
  private sending = false;

  constructor(
    readonly label: string,
    private readonly viewer: number,
  ) {
    super();
  }

  send(data: Data) {
    if (this.readyState !== "open") throw new DOMException("The channel is not open", "InvalidStateError");
    this.queue.push(data);
    this.bufferedAmount += sizeOf(data);
    if (!this.sending) void this.pump();
  }

  private async pump() {
    this.sending = true;
    try {
      while (this.queue.length > 0 && this.readyState === "open") {
        const batch = this.label === FILES_CHANNEL ? this.queue.splice(0, 1) : this.queue.splice(0);
        await this.deliver(batch);
        const before = this.bufferedAmount;
        this.bufferedAmount -= batch.reduce((sum, d) => sum + sizeOf(d), 0);
        if (before > this.bufferedAmountLowThreshold && this.bufferedAmount <= this.bufferedAmountLowThreshold) {
          this.emit("bufferedamountlow");
        }
      }
    } catch {
      // The connection is gone.
      this.closed();
    } finally {
      this.sending = false;
    }
  }

  private async deliver(batch: Data[]) {
    if (this.label !== FILES_CHANNEL) {
      await call("native_viewer_input", { id: this.viewer, messages: batch });
      return;
    }
    const [data] = batch;
    if (typeof data === "string") await call("native_viewer_send_text", { id: this.viewer, text: data });
    else if (data) await invoke("native_viewer_send_bytes", data, { headers: { "x-viewer": String(this.viewer) } });
  }

  opened() {
    if (this.readyState !== "connecting") return;
    this.readyState = "open";
    this.emit("open");
  }

  closed() {
    if (this.readyState === "closed") return;
    this.readyState = "closed";
    this.queue = [];
    this.bufferedAmount = 0;
    this.emit("close");
  }

  received(data: string | ArrayBuffer) {
    if (this.readyState === "open") this.emit("message", { data });
  }
}

export class NativePeerConnection extends Emitter {
  connectionState: RTCPeerConnectionState = "new";
  iceGatheringState: RTCIceGatheringState = "new";
  remoteDescription: RTCSessionDescriptionInit | null = null;
  localDescription: RTCSessionDescriptionInit | null = null;

  private readonly picture = new NativePicture();
  private readonly channels = new Map<string, NativeDataChannel>();
  private readonly viewer: Promise<number>;
  private id = 0;
  private answer = "";
  /** Candidates found before the answer they belong to was handed over. */
  private held: (RTCIceCandidateInit | null)[] | null = [];
  private stats: NativeStats | null = null;
  private relayed: boolean | null = null;
  private statsAt = 0;
  private packets = { received: 0, lost: 0 };
  private isClosed = false;

  constructor(
    private config: RTCConfiguration,
    private readonly trickle: boolean,
  ) {
    super();
    const events = new Channel<NativeEvent | ArrayBuffer>();
    events.onmessage = (event) => this.onEvent(event);
    this.viewer = call<number>("native_viewer_open", {
      iceServers: config.iceServers ?? [],
      trickle,
      relayOnly: config.iceTransportPolicy === "relay",
      events,
    }).then((id) => {
      this.id = id;
      if (this.isClosed) void call("native_viewer_close", { id }).catch(() => undefined);
      return id;
    });
    // Reported by the first call that waits for it.
    this.viewer.catch(() => undefined);
  }

  /** Applies the host's offer; Rust answers it in the same step. */
  async setRemoteDescription(offer: RTCSessionDescriptionInit): Promise<void> {
    const id = await this.viewer;
    const first = this.remoteDescription === null;
    this.held ??= [];
    this.answer = await call<string>("native_viewer_answer", { id, offer: offer.sdp ?? "" });
    this.remoteDescription = offer;
    if (first) {
      this.setState("connecting");
      this.picture.start(id);
      this.emit("track", { receiver: {}, streams: [this.picture] });
    }
  }

  async createAnswer(): Promise<RTCSessionDescriptionInit> {
    return { type: "answer", sdp: this.answer };
  }

  async setLocalDescription(answer: RTCSessionDescriptionInit): Promise<void> {
    this.localDescription = answer;
    // On the LAN the answer has every candidate already.
    if (!this.trickle) this.iceGatheringState = "complete";
    // As in a browser: candidates follow once the answer has been taken.
    setTimeout(() => {
      const held = this.held ?? [];
      this.held = null;
      for (const c of held) this.candidate(c);
    }, 0);
  }

  async addIceCandidate(candidate: RTCIceCandidateInit): Promise<void> {
    if (candidate.candidate) await call("native_viewer_candidate", { id: await this.viewer, candidate: candidate.candidate });
  }

  getConfiguration(): RTCConfiguration {
    return this.config;
  }

  setConfiguration(config: RTCConfiguration) {
    this.config = config;
    void this.viewer
      .then((id) => call("native_viewer_ice_servers", { id, iceServers: config.iceServers ?? [] }))
      .catch(() => undefined);
  }

  /** The entries `ViewerPeer` reads, shaped like a browser's `RTCStatsReport`. */
  async getStats(): Promise<Map<string, Record<string, unknown>>> {
    const report = new Map<string, Record<string, unknown>>();
    const add = (s: Record<string, unknown> & { id: string }) => report.set(s.id, s);
    const s = this.stats;
    if (s) {
      add({
        id: "video",
        type: "inbound-rtp",
        kind: "video",
        timestamp: this.statsAt,
        bytesReceived: s.bytesReceived,
        packetsReceived: this.packets.received,
        packetsLost: this.packets.lost,
        framesPerSecond: s.fps,
        frameWidth: s.width,
        frameHeight: s.height,
        framesDropped: s.framesDropped,
        jitter: s.jitterMs === null ? undefined : s.jitterMs / 1000,
        decoderImplementation: s.decoder,
      });
    }
    if (this.relayed !== null) {
      add({ id: "transport", type: "transport", selectedCandidatePairId: "pair" });
      add({
        id: "pair",
        type: "candidate-pair",
        state: "succeeded",
        localCandidateId: "local",
        remoteCandidateId: "remote",
        currentRoundTripTime: s && s.rttMs !== null ? s.rttMs / 1000 : undefined,
      });
      add({ id: "local", type: "local-candidate", candidateType: this.relayed ? "relay" : "host" });
      add({ id: "remote", type: "remote-candidate", candidateType: "host" });
    }
    return report;
  }

  close() {
    if (this.isClosed) return;
    this.isClosed = true;
    this.connectionState = "closed";
    this.picture.stop();
    this.channels.forEach((c) => c.closed());
    if (this.id) void call("native_viewer_close", { id: this.id }).catch(() => undefined);
  }

  private setState(state: RTCPeerConnectionState) {
    if (this.connectionState === state) return;
    this.connectionState = state;
    this.emit("connectionstatechange");
  }

  private candidate(candidate: RTCIceCandidateInit | null) {
    if (this.isClosed) return;
    if (this.held) this.held.push(candidate);
    else this.emit("icecandidate", { candidate });
  }

  private onEvent(event: NativeEvent | ArrayBuffer) {
    if (this.isClosed) return;
    if (event instanceof ArrayBuffer) {
      this.channels.get(FILES_CHANNEL)?.received(event);
      return;
    }
    switch (event.t) {
      case "candidate":
        this.candidate(event.candidate);
        break;
      case "gatheringDone":
        this.candidate(null);
        break;
      case "state":
        if (event.state === "connected") this.relayed = event.relayed;
        if (event.state === "closed" || event.state === "failed") this.channels.forEach((c) => c.closed());
        this.setState(event.state);
        break;
      case "channel":
        this.onChannel(event.label, event.open);
        break;
      case "message":
        this.channels.get(event.label)?.received(event.text);
        break;
      case "stats":
        this.stats = event;
        this.statsAt = performance.now();
        if (this.relayed !== null) this.relayed = event.relayed;
        // Rust measures the share of lost packets; the reader wants running counts.
        this.packets.lost += event.lossPercent * 10;
        this.packets.received += 1000 - event.lossPercent * 10;
        break;
    }
  }

  private onChannel(label: string, open: boolean) {
    if (!open) {
      this.channels.get(label)?.closed();
      this.channels.delete(label);
      return;
    }
    const channel = new NativeDataChannel(label, this.id);
    this.channels.set(label, channel);
    this.emit("datachannel", { channel });
    channel.opened();
  }
}

/** Width, height and a reserved number, each `u32` (src-tauri/src/viewer/decoder.rs). */
const PICTURE_HEADER = 12;

export interface I420 {
  width: number;
  height: number;
  y: Uint8Array;
  u: Uint8Array;
  v: Uint8Array;
}

/** Unpacks a picture from Rust; null for an empty or damaged one. */
export function parsePicture(buffer: ArrayBuffer): I420 | null {
  if (buffer.byteLength <= PICTURE_HEADER) return null;
  const header = new DataView(buffer);
  const width = header.getUint32(0, true);
  const height = header.getUint32(4, true);
  const luma = width * height;
  const chroma = (width >> 1) * (height >> 1);
  if (!luma || buffer.byteLength !== PICTURE_HEADER + luma + 2 * chroma) return null;
  return {
    width,
    height,
    y: new Uint8Array(buffer, PICTURE_HEADER, luma),
    u: new Uint8Array(buffer, PICTURE_HEADER + luma, chroma),
    v: new Uint8Array(buffer, PICTURE_HEADER + luma + chroma, chroma),
  };
}

/** The remote screen as Rust decodes it: fetched picture by picture and drawn on a canvas. */
export class NativePicture {
  videoWidth = 0;
  videoHeight = 0;
  private canvas: HTMLCanvasElement | null = null;
  private painter: Painter | null = null;
  private onFirst: (() => void) | null = null;
  /** Shown again when the canvas is replaced: a still screen sends no new picture. */
  private latest: I420 | null = null;
  private running = false;

  /** Draws on `canvas` from now on; `onFirst` hears about the first picture. */
  attach(canvas: HTMLCanvasElement, onFirst: () => void): () => void {
    this.canvas = canvas;
    this.painter = createPainter(canvas);
    this.onFirst = onFirst;
    if (this.latest) this.show(this.latest);
    return () => {
      if (this.canvas !== canvas) return;
      this.canvas = null;
      this.painter = null;
      this.onFirst = null;
    };
  }

  getBoundingClientRect(): DOMRect {
    return this.canvas?.getBoundingClientRect() ?? new DOMRect();
  }

  start(viewer: number) {
    this.running = true;
    void this.fetchAll(viewer);
  }

  stop() {
    this.running = false;
  }

  private async fetchAll(viewer: number) {
    let failures = 0;
    while (this.running) {
      try {
        const picture = parsePicture(await call<ArrayBuffer>("native_viewer_picture", { id: viewer }));
        failures = 0;
        if (picture && this.running) this.show(picture);
      } catch {
        // Closed by the other side, or a call that got lost.
        if (++failures >= 5) return;
        await new Promise((r) => setTimeout(r, RETRY_MS));
      }
    }
  }

  private show(picture: I420) {
    this.latest = picture;
    this.videoWidth = picture.width;
    this.videoHeight = picture.height;
    if (!this.canvas || !this.painter) return;
    if (this.canvas.width !== picture.width || this.canvas.height !== picture.height) {
      this.canvas.width = picture.width;
      this.canvas.height = picture.height;
    }
    this.painter(picture);
    this.onFirst?.();
    this.onFirst = null;
  }
}

type Painter = (picture: I420) => void;

const VERTEX = `
attribute vec2 at;
varying vec2 pos;
void main() {
  pos = vec2(at.x + 1.0, 1.0 - at.y) / 2.0;
  gl_Position = vec4(at, 0.0, 1.0);
}`;

/** BT.709, 16–235: what the hosts encode. */
const FRAGMENT = `
precision mediump float;
varying vec2 pos;
uniform sampler2D planeY, planeU, planeV;
void main() {
  float y = 1.1644 * (texture2D(planeY, pos).r - 0.0627);
  float u = texture2D(planeU, pos).r - 0.5020;
  float v = texture2D(planeV, pos).r - 0.5020;
  gl_FragColor = vec4(y + 1.7927 * v, y - 0.2132 * u - 0.5329 * v, y + 2.1124 * u, 1.0);
}`;

function createPainter(canvas: HTMLCanvasElement): Painter | null {
  return webglPainter(canvas) ?? plainPainter(canvas);
}

function webglPainter(canvas: HTMLCanvasElement): Painter | null {
  const gl = canvas.getContext("webgl", { alpha: false, antialias: false, depth: false });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, FRAGMENT],
  ] as const) {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const at = gl.getAttribLocation(program, "at");
  gl.enableVertexAttribArray(at);
  gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  ["planeY", "planeU", "planeV"].forEach((name, unit) => {
    gl.uniform1i(gl.getUniformLocation(program, name), unit);
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    for (const [key, value] of [
      [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE],
      [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE],
      [gl.TEXTURE_MIN_FILTER, gl.LINEAR],
      [gl.TEXTURE_MAG_FILTER, gl.LINEAR],
    ] as const) {
      gl.texParameteri(gl.TEXTURE_2D, key, value);
    }
  });
  return (p) => {
    gl.viewport(0, 0, p.width, p.height);
    const plane = (unit: number, width: number, height: number, data: Uint8Array) => {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE, width, height, 0, gl.LUMINANCE, gl.UNSIGNED_BYTE, data);
    };
    plane(0, p.width, p.height, p.y);
    plane(1, p.width >> 1, p.height >> 1, p.u);
    plane(2, p.width >> 1, p.height >> 1, p.v);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  };
}

/** Without WebGL: slower, the same picture. */
function plainPainter(canvas: HTMLCanvasElement): Painter | null {
  const context = canvas.getContext("2d", { alpha: false });
  if (!context) return null;
  let image: ImageData | null = null;
  return (p) => {
    if (image?.width !== p.width || image.height !== p.height) image = context.createImageData(p.width, p.height);
    toRgba(p, image.data);
    context.putImageData(image, 0, 0);
  };
}

/** I420 (BT.709, 16–235) to RGBA. */
export function toRgba(p: I420, out: Uint8ClampedArray) {
  const half = p.width >> 1;
  for (let row = 0, o = 0; row < p.height; row++) {
    for (let col = 0; col < p.width; col++, o += 4) {
      const c = Math.min(row >> 1, (p.height >> 1) - 1) * half + Math.min(col >> 1, half - 1);
      const y = 1.1644 * ((p.y[row * p.width + col] ?? 0) - 16);
      const u = (p.u[c] ?? 128) - 128;
      const v = (p.v[c] ?? 128) - 128;
      out[o] = y + 1.7927 * v;
      out[o + 1] = y - 0.2132 * u - 0.5329 * v;
      out[o + 2] = y + 2.1124 * u;
      out[o + 3] = 255;
    }
  }
}
