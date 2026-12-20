import type { Transfer, TransferState } from "@/types";

/**
 * The viewer's side of file transfer on the `files` data channel (the host's side is
 * src-tauri/src/session/files.rs; messages in src-tauri/src/files/protocol.rs).
 *
 * One file at a time each way. A file starts with a `file` message; its bytes follow as
 * binary messages and end with `end`. The receiver answers `saved` or `refused`.
 * Received bytes are handed to Rust in batches, which saves them to Downloads.
 */

/** Bytes of a file per binary message (`CHUNK_BYTES`). */
export const CHUNK_BYTES = 16 * 1024;
/** Longest binary message accepted (`MAX_CHUNK_BYTES`). */
const MAX_CHUNK_BYTES = 64 * 1024;
/** Longest text message accepted (`MAX_MESSAGE_BYTES`). */
const MAX_MESSAGE_BYTES = 2048;
const MAX_NAME_CHARS = 255;
/** File bytes are queued only while the channel holds less than this… */
const HIGH_WATER = 1024 * 1024;
/** …and sending resumes below this. */
const LOW_WATER = 256 * 1024;
/** Read from disk in pieces this big, sent in `CHUNK_BYTES` messages. */
const READ_BYTES = 256 * 1024;
/** Received bytes go to Rust in batches this big. */
const WRITE_BATCH = 1024 * 1024;
/** Progress reaches the interface at most this often. */
const PROGRESS_MS = 250;
/** The list keeps this many files; the oldest finished ones go first. */
const MAX_LISTED = 100;

export type RefuseReason = "off" | "error" | "cancelled";

export type FileMessage =
  | { t: "file"; id: number; name: string; size: number }
  | { t: "end"; id: number }
  | { t: "cancel"; id: number }
  | { t: "saved"; id: number }
  | { t: "refused"; id: number; reason: RefuseReason };

const isId = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 0xffff_ffff;

/** Parses and checks one text message; null for anything malformed. */
export function parseFileMessage(text: string): FileMessage | null {
  if (text.length > MAX_MESSAGE_BYTES) return null;
  let m: Record<string, unknown>;
  try {
    m = JSON.parse(text) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!m || typeof m !== "object" || !isId(m.id)) return null;
  const id = m.id;
  switch (m.t) {
    case "file": {
      const { name, size } = m;
      if (typeof name !== "string" || name.length === 0 || [...name].length > MAX_NAME_CHARS || name.includes("\0")) return null;
      if (typeof size !== "number" || !Number.isSafeInteger(size) || size < 0) return null;
      return { t: "file", id, name, size };
    }
    case "end":
    case "cancel":
    case "saved":
      return { t: m.t, id };
    case "refused":
      return m.reason === "off" || m.reason === "error" || m.reason === "cancelled" ? { t: "refused", id, reason: m.reason } : null;
    default:
      return null;
  }
}

/** What the viewer's file transfer needs of the data channel. */
export interface FilesChannel {
  readonly readyState: RTCDataChannelState;
  readonly bufferedAmount: number;
  bufferedAmountLowThreshold: number;
  send(data: string | ArrayBuffer | Uint8Array<ArrayBuffer>): void;
  addEventListener(type: "bufferedamountlow" | "close", listener: () => void): void;
  removeEventListener(type: "bufferedamountlow" | "close", listener: () => void): void;
}

/** Where received files are saved (Rust, through commands). */
export interface ReceiveSink {
  start(name: string, size: number): Promise<number>;
  write(id: number, bytes: Uint8Array): Promise<void>;
  finish(id: number): Promise<string>;
  abort(id: number): Promise<void>;
}

/** A file picked here: a `File` from a picker or a drop. */
export type Outgoing = Pick<Blob, "size" | "slice"> & { readonly name: string };

interface Receiving {
  id: number;
  size: number;
  received: number;
  /** Rust's id of the file being saved. */
  sink: Promise<number>;
  pending: Uint8Array[];
  pendingBytes: number;
  /** Writes to Rust, in order. */
  chain: Promise<void>;
  /** Stopped or failed: nothing more is written. */
  stopped: boolean;
}

interface Sending {
  id: number;
  file: Outgoing;
  sent: number;
}

export class FileTransfers {
  private allowed = false;
  private list: Transfer[] = [];
  private nextId = 0;
  private queue: { id: number; file: Outgoing }[] = [];
  private sending: Sending | null = null;
  private receiving: Receiving | null = null;
  private pumping = false;
  private disposed = false;
  private progressTimer: ReturnType<typeof setTimeout> | null = null;
  private lastProgress = 0;
  private wake: (() => void) | null = null;

  constructor(
    private readonly channel: FilesChannel,
    private readonly sink: ReceiveSink,
    private readonly onChange: (transfers: Transfer[]) => void,
    private readonly onSaved: (transfer: Transfer) => void = () => undefined,
  ) {
    channel.bufferedAmountLowThreshold = LOW_WATER;
    channel.addEventListener("bufferedamountlow", this.onLow);
    channel.addEventListener("close", this.onClose);
  }

  get transfers(): Transfer[] {
    return this.list;
  }

  get isAllowed(): boolean {
    return this.allowed;
  }

  /** Transfer became possible or impossible; when it stops, everything in progress stops. */
  setAllowed(allowed: boolean) {
    if (this.allowed === allowed || this.disposed) return;
    this.allowed = allowed;
    if (allowed) return;
    const incoming = this.receiving;
    if (incoming) {
      this.dropReceiving(incoming);
      this.post({ t: "refused", id: incoming.id, reason: "off" });
      this.setState(keyIn(incoming.id), "refused");
    }
    if (this.sending) {
      this.post({ t: "cancel", id: this.sending.id });
      this.setState(keyOut(this.sending.id), "refused");
      this.sending = null;
    }
    for (const q of this.queue) this.setState(keyOut(q.id), "refused");
    this.queue = [];
  }

  /** Files picked here to send to the host. */
  send(files: Outgoing[]) {
    if (!this.allowed || this.disposed) return;
    for (const file of files) {
      const id = ++this.nextId;
      this.add({ key: keyOut(id), incoming: false, name: file.name, size: file.size, done: 0, state: "queued", path: null });
      this.queue.push({ id, file });
    }
    void this.pump();
  }

  /** The person here stopped a file. */
  cancel(key: string) {
    const [dir, raw] = key.split("-");
    const id = Number(raw);
    if (dir === "out") {
      if (this.sending?.id === id) {
        this.sending = null;
        this.post({ t: "cancel", id });
        this.setState(key, "cancelled");
        void this.pump();
      } else if (this.queue.some((q) => q.id === id)) {
        this.queue = this.queue.filter((q) => q.id !== id);
        this.setState(key, "cancelled");
      }
    } else if (dir === "in" && this.receiving?.id === id) {
      this.dropReceiving(this.receiving);
      this.post({ t: "refused", id, reason: "cancelled" });
      this.setState(key, "cancelled");
    }
  }

  /** A message from the host on the `files` channel. */
  onMessage(data: string | ArrayBuffer) {
    if (this.disposed) return;
    if (typeof data !== "string") {
      this.onData(new Uint8Array(data));
      return;
    }
    const m = parseFileMessage(data);
    if (!m) return;
    switch (m.t) {
      case "file":
        this.onFile(m.id, m.name, m.size);
        break;
      case "end":
        if (this.receiving?.id === m.id) this.finishReceiving(this.receiving);
        break;
      case "cancel":
        if (this.receiving?.id === m.id) {
          this.dropReceiving(this.receiving);
          this.setState(keyIn(m.id), "stopped");
        }
        break;
      case "saved":
        this.update(keyOut(m.id), (t) => ({ ...t, done: t.size, state: "done" }));
        break;
      case "refused":
        this.setState(keyOut(m.id), m.reason === "off" ? "refused" : m.reason === "error" ? "failed" : "stopped");
        this.queue = this.queue.filter((q) => q.id !== m.id);
        if (this.sending?.id === m.id) {
          this.sending = null;
          void this.pump();
        }
        break;
    }
  }

  /** The session ended: unfinished received files are deleted. */
  dispose() {
    if (this.disposed) return;
    this.onClose();
    this.disposed = true;
    this.channel.removeEventListener("bufferedamountlow", this.onLow);
    this.channel.removeEventListener("close", this.onClose);
    if (this.progressTimer) clearTimeout(this.progressTimer);
  }

  private onLow = () => {
    this.wake?.();
  };

  private onClose = () => {
    if (this.receiving) {
      this.setState(keyIn(this.receiving.id), "failed");
      this.dropReceiving(this.receiving);
    }
    if (this.sending) this.setState(keyOut(this.sending.id), "failed");
    for (const q of this.queue) this.setState(keyOut(q.id), "failed");
    this.sending = null;
    this.queue = [];
    this.allowed = false;
    this.wake?.();
  };

  // ------------------------------------------------------------ sending

  private async pump() {
    if (this.pumping) return;
    this.pumping = true;
    try {
      while (!this.disposed) {
        if (!this.sending) {
          const next = this.queue.shift();
          if (!next) break;
          this.sending = { id: next.id, file: next.file, sent: 0 };
          this.setState(keyOut(next.id), "active");
          this.post({ t: "file", id: next.id, name: next.file.name, size: next.file.size });
        }
        const s = this.sending;
        if (s.sent >= s.file.size) {
          // Done once the host says it saved the file.
          this.post({ t: "end", id: s.id });
          this.sending = null;
          continue;
        }
        if (this.channel.bufferedAmount > HIGH_WATER) {
          await new Promise<void>((resolve) => {
            this.wake = resolve;
          });
          this.wake = null;
          continue;
        }
        let piece: Uint8Array;
        try {
          piece = new Uint8Array(await s.file.slice(s.sent, Math.min(s.sent + READ_BYTES, s.file.size)).arrayBuffer());
        } catch {
          if (this.sending === s) {
            this.post({ t: "cancel", id: s.id });
            this.setState(keyOut(s.id), "failed");
            this.sending = null;
          }
          continue;
        }
        // Stopped or refused while reading.
        if (this.sending !== s) continue;
        if (piece.length === 0) {
          this.post({ t: "cancel", id: s.id });
          this.setState(keyOut(s.id), "failed");
          this.sending = null;
          continue;
        }
        for (let at = 0; at < piece.length; at += CHUNK_BYTES) {
          if (!this.trySend(piece.slice(at, at + CHUNK_BYTES))) {
            this.setState(keyOut(s.id), "failed");
            this.sending = null;
            break;
          }
        }
        if (this.sending !== s) continue;
        s.sent += piece.length;
        this.progress(keyOut(s.id), s.sent);
      }
    } finally {
      this.pumping = false;
    }
  }

  private trySend(data: string | Uint8Array<ArrayBuffer>): boolean {
    if (this.channel.readyState !== "open") return false;
    try {
      this.channel.send(data);
      return true;
    } catch {
      return false;
    }
  }

  private post(message: FileMessage) {
    this.trySend(JSON.stringify(message));
  }

  // ------------------------------------------------------------ receiving

  private onFile(id: number, name: string, size: number) {
    if (this.receiving) {
      // A new file before the end of the last one: the last one is incomplete.
      const previous = this.receiving;
      this.dropReceiving(previous);
      this.post({ t: "refused", id: previous.id, reason: "error" });
      this.setState(keyIn(previous.id), "failed");
    }
    if (!this.allowed) {
      this.post({ t: "refused", id, reason: "off" });
      return;
    }
    const sink = this.sink.start(name, size);
    const r: Receiving = { id, size, received: 0, sink, pending: [], pendingBytes: 0, chain: sink.then(() => undefined), stopped: false };
    this.receiving = r;
    this.add({ key: keyIn(id), incoming: true, name, size, done: 0, state: "active", path: null });
    r.chain = r.chain.catch((e: unknown) => this.failReceiving(r, e));
  }

  private onData(bytes: Uint8Array) {
    const r = this.receiving;
    // Still in flight after a refusal.
    if (!r) return;
    if (bytes.length > MAX_CHUNK_BYTES || r.received + bytes.length > r.size) {
      this.failReceiving(r, new Error("more data than announced"));
      return;
    }
    r.received += bytes.length;
    r.pending.push(bytes);
    r.pendingBytes += bytes.length;
    if (r.pendingBytes >= WRITE_BATCH) this.flush(r);
    this.progress(keyIn(r.id), r.received);
  }

  private flush(r: Receiving) {
    if (r.pendingBytes === 0) return;
    const batch = concat(r.pending, r.pendingBytes);
    r.pending = [];
    r.pendingBytes = 0;
    r.chain = r.chain
      .then(async () => {
        if (!r.stopped) await this.sink.write(await r.sink, batch);
      })
      .catch((e: unknown) => this.failReceiving(r, e));
  }

  private finishReceiving(r: Receiving) {
    this.flush(r);
    this.receiving = null;
    r.chain = r.chain
      .then(async () => {
        if (r.stopped) return;
        if (r.received !== r.size) throw new Error("the file arrived incomplete");
        const path = await this.sink.finish(await r.sink);
        let saved: Transfer | undefined;
        this.update(keyIn(r.id), (t) => (saved = { ...t, done: t.size, state: "done", path }));
        this.post({ t: "saved", id: r.id });
        if (saved) this.onSaved(saved);
      })
      .catch((e: unknown) => this.failReceiving(r, e));
  }

  /** Saving failed: the host hears it and the partial file is deleted. */
  private failReceiving(r: Receiving, _error: unknown) {
    const current = this.list.find((t) => t.key === keyIn(r.id));
    if (!current || current.state !== "active") return;
    r.stopped = true;
    if (this.receiving === r) this.receiving = null;
    void r.sink.then((id) => this.sink.abort(id)).catch(() => undefined);
    this.post({ t: "refused", id: r.id, reason: "error" });
    this.setState(keyIn(r.id), "failed");
  }

  /** Stops saving a file; what arrived of it is deleted. */
  private dropReceiving(r: Receiving) {
    r.stopped = true;
    if (this.receiving === r) this.receiving = null;
    r.pending = [];
    r.pendingBytes = 0;
    void r.chain.then(() => r.sink).then((id) => this.sink.abort(id)).catch(() => undefined);
  }

  // ------------------------------------------------------------ list

  private add(t: Transfer) {
    if (this.list.length >= MAX_LISTED) {
      const i = this.list.findIndex((x) => x.state !== "queued" && x.state !== "active");
      if (i >= 0) this.list = this.list.filter((_, j) => j !== i);
    }
    this.list = [...this.list, t];
    this.changed(true);
  }

  private update(key: string, change: (t: Transfer) => Transfer) {
    let found = false;
    this.list = this.list.map((t) => {
      if (t.key !== key) return t;
      found = true;
      return change(t);
    });
    if (found) this.changed(true);
  }

  private setState(key: string, state: TransferState) {
    const t = this.list.find((x) => x.key === key);
    if (t && t.state !== state) this.update(key, (x) => ({ ...x, state }));
  }

  private progress(key: string, done: number) {
    const i = this.list.findIndex((t) => t.key === key);
    if (i < 0) return;
    this.list = this.list.map((t, j) => (j === i ? { ...t, done: Math.min(done, t.size) } : t));
    this.changed(false);
  }

  private changed(urgent: boolean) {
    if (this.disposed) return;
    const now = Date.now();
    if (urgent || now - this.lastProgress >= PROGRESS_MS) {
      if (this.progressTimer) clearTimeout(this.progressTimer);
      this.progressTimer = null;
      this.lastProgress = now;
      this.onChange(this.list);
      return;
    }
    this.progressTimer ??= setTimeout(() => {
      this.progressTimer = null;
      this.lastProgress = Date.now();
      this.onChange(this.list);
    }, PROGRESS_MS - (now - this.lastProgress));
  }
}

const keyIn = (id: number) => `in-${id}`;
const keyOut = (id: number) => `out-${id}`;

function concat(parts: Uint8Array[], total: number): Uint8Array {
  if (parts.length === 1 && parts[0]) return parts[0];
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}
