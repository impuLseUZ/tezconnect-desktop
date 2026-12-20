import { describe, expect, it } from "vitest";
import { CHUNK_BYTES, FileTransfers, parseFileMessage, type FilesChannel, type ReceiveSink } from "@/lib/fileTransfer";
import type { Transfer } from "@/types";

class FakeChannel implements FilesChannel {
  readyState: RTCDataChannelState = "open";
  bufferedAmount = 0;
  bufferedAmountLowThreshold = 0;
  sent: (string | Uint8Array)[] = [];
  private listeners = new Map<string, Set<() => void>>();
  send(data: string | ArrayBuffer | Uint8Array<ArrayBuffer>) {
    this.sent.push(typeof data === "string" ? data : new Uint8Array(data));
  }
  addEventListener(type: string, listener: () => void) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set());
    this.listeners.get(type)!.add(listener);
  }
  removeEventListener(type: string, listener: () => void) {
    this.listeners.get(type)?.delete(listener);
  }
  fire(type: string) {
    this.listeners.get(type)?.forEach((l) => l());
  }
  texts() {
    return this.sent.filter((d): d is string => typeof d === "string").map((d) => JSON.parse(d));
  }
  bytes() {
    return this.sent.filter((d): d is Uint8Array => typeof d !== "string");
  }
}

class FakeSink implements ReceiveSink {
  files = new Map<number, { name: string; data: number[]; state: string }>();
  next = 0;
  failWrite = false;
  async start(name: string) {
    const id = ++this.next;
    this.files.set(id, { name, data: [], state: "open" });
    return id;
  }
  async write(id: number, bytes: Uint8Array) {
    if (this.failWrite) throw new Error("disk full");
    this.files.get(id)!.data.push(...bytes);
  }
  async finish(id: number) {
    this.files.get(id)!.state = "saved";
    return `C:/Downloads/Tez Connect/${this.files.get(id)!.name}`;
  }
  async abort(id: number) {
    this.files.get(id)!.state = "aborted";
  }
}

const settle = () => new Promise((r) => setTimeout(r, 0));

function setup() {
  const channel = new FakeChannel();
  const sink = new FakeSink();
  let last: Transfer[] = [];
  const saved: Transfer[] = [];
  const files = new FileTransfers(channel, sink, (t) => (last = t), (t) => saved.push(t));
  return { channel, sink, files, saved, list: () => last, state: (key: string) => files.transfers.find((t) => t.key === key)?.state };
}

const msg = (m: object) => JSON.stringify(m);

describe("file messages", () => {
  it("accepts well-formed ones only", () => {
    expect(parseFileMessage('{"t":"file","id":1,"name":"a.txt","size":3}')).toEqual({ t: "file", id: 1, name: "a.txt", size: 3 });
    expect(parseFileMessage('{"t":"refused","id":2,"reason":"off"}')).toEqual({ t: "refused", id: 2, reason: "off" });
    expect(parseFileMessage('{"t":"saved","id":2}')).toEqual({ t: "saved", id: 2 });
    expect(parseFileMessage('{"t":"file","id":1,"name":"","size":3}')).toBeNull();
    expect(parseFileMessage('{"t":"file","id":1,"name":"a","size":-1}')).toBeNull();
    expect(parseFileMessage('{"t":"file","id":1.5,"name":"a","size":1}')).toBeNull();
    expect(parseFileMessage('{"t":"refused","id":1,"reason":"maybe"}')).toBeNull();
    expect(parseFileMessage('{"t":"end"}')).toBeNull();
    expect(parseFileMessage("nope")).toBeNull();
  });
});

describe("sending to the host", () => {
  it("sends files one after another in chunks", async () => {
    const { channel, files, state } = setup();
    files.setAllowed(true);
    const big = new Uint8Array(CHUNK_BYTES * 2 + 5).map((_, i) => i % 251);
    files.send([new File([big], "big.bin"), new File(["hi"], "b.txt")]);
    await settle();
    await settle();
    expect(channel.texts()).toEqual([
      { t: "file", id: 1, name: "big.bin", size: big.length },
      { t: "end", id: 1 },
      { t: "file", id: 2, name: "b.txt", size: 2 },
      { t: "end", id: 2 },
    ]);
    const chunks = channel.bytes();
    expect(chunks.length).toBe(4);
    expect(chunks.every((c) => c.length <= CHUNK_BYTES)).toBe(true);
    expect([...chunks.slice(0, 3).flatMap((c) => [...c])]).toEqual([...big]);
    expect(state("out-1")).toBe("active");
    files.onMessage(msg({ t: "saved", id: 1 }));
    files.onMessage(msg({ t: "refused", id: 2, reason: "error" }));
    expect(state("out-1")).toBe("done");
    expect(state("out-2")).toBe("failed");
  });

  it("waits while the channel is full", async () => {
    const { channel, files } = setup();
    files.setAllowed(true);
    channel.bufferedAmount = 2 * 1024 * 1024;
    files.send([new File(["abc"], "a.txt")]);
    await settle();
    expect(channel.bytes().length).toBe(0);
    channel.bufferedAmount = 0;
    channel.fire("bufferedamountlow");
    await settle();
    await settle();
    expect(channel.bytes().length).toBe(1);
  });

  it("sends nothing while not allowed", async () => {
    const { channel, files } = setup();
    files.send([new File(["abc"], "a.txt")]);
    await settle();
    expect(channel.sent).toEqual([]);
  });
});

describe("receiving from the host", () => {
  it("saves a file and tells the host", async () => {
    const { channel, sink, files, saved, state } = setup();
    files.setAllowed(true);
    files.onMessage(msg({ t: "file", id: 4, name: "отчёт.pdf", size: 5 }));
    files.onMessage(new Uint8Array([1, 2, 3]).buffer);
    files.onMessage(new Uint8Array([4, 5]).buffer);
    files.onMessage(msg({ t: "end", id: 4 }));
    await settle();
    await settle();
    expect(sink.files.get(1)).toEqual({ name: "отчёт.pdf", data: [1, 2, 3, 4, 5], state: "saved" });
    expect(channel.texts()).toEqual([{ t: "saved", id: 4 }]);
    expect(state("in-4")).toBe("done");
    expect(saved[0]?.path).toBe("C:/Downloads/Tez Connect/отчёт.pdf");
  });

  it("refuses files while not allowed", () => {
    const { channel, files } = setup();
    files.onMessage(msg({ t: "file", id: 1, name: "a", size: 1 }));
    files.onMessage(new Uint8Array([1]).buffer);
    expect(channel.texts()).toEqual([{ t: "refused", id: 1, reason: "off" }]);
    expect(files.transfers).toEqual([]);
  });

  it("fails a file with too many bytes or a failed write", async () => {
    const { channel, sink, files, state } = setup();
    files.setAllowed(true);
    files.onMessage(msg({ t: "file", id: 1, name: "a", size: 1 }));
    files.onMessage(new Uint8Array([1, 2]).buffer);
    expect(state("in-1")).toBe("failed");
    expect(channel.texts()).toEqual([{ t: "refused", id: 1, reason: "error" }]);

    sink.failWrite = true;
    files.onMessage(msg({ t: "file", id: 2, name: "b", size: 2 }));
    files.onMessage(new Uint8Array([1, 2]).buffer);
    files.onMessage(msg({ t: "end", id: 2 }));
    await settle();
    await settle();
    expect(state("in-2")).toBe("failed");
    expect(sink.files.get(2)?.state).toBe("aborted");
  });

  it("stops everything when control is withdrawn", async () => {
    const { channel, sink, files, state } = setup();
    files.setAllowed(true);
    channel.bufferedAmount = 2 * 1024 * 1024;
    files.send([new File(["abc"], "a.txt"), new File(["d"], "d.txt")]);
    files.onMessage(msg({ t: "file", id: 9, name: "x", size: 10 }));
    await settle();
    files.setAllowed(false);
    await settle();
    expect(channel.texts()).toEqual([
      { t: "file", id: 1, name: "a.txt", size: 3 },
      { t: "refused", id: 9, reason: "off" },
      { t: "cancel", id: 1 },
    ]);
    expect(["in-9", "out-1", "out-2"].map(state)).toEqual(["refused", "refused", "refused"]);
    expect(sink.files.get(1)?.state).toBe("aborted");
  });

  it("cancels here", async () => {
    const { channel, sink, files, state } = setup();
    files.setAllowed(true);
    files.onMessage(msg({ t: "file", id: 3, name: "x", size: 10 }));
    await settle();
    files.cancel("in-3");
    await settle();
    expect(channel.texts()).toEqual([{ t: "refused", id: 3, reason: "cancelled" }]);
    expect(state("in-3")).toBe("cancelled");
    expect(sink.files.get(1)?.state).toBe("aborted");
  });
});
