import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WebCandidate } from "@/types";
import { ViewerPeer, type ViewerStats } from "./viewerPeer";
import { NativePicture, parsePicture, toRgba } from "./nativePeer";

/** The Rust side: records the calls and lets the test send events. */
const core = vi.hoisted(() => ({
  calls: [] as { command: string; args: unknown }[],
  emit: (_: unknown): void => undefined,
  hold: null as Promise<void> | null,
}));

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage = (_: unknown): void => undefined;
    constructor() {
      core.emit = (event) => this.onmessage(event);
    }
  },
  invoke: async (command: string, args: unknown) => {
    core.calls.push({ command, args });
    if (command === "native_viewer_open") return 7;
    if (command === "native_viewer_answer") return "v=0\r\nanswer\r\n";
    if (command === "native_viewer_picture") return new Promise(() => undefined);
    if (command === "native_viewer_input" && core.hold) await core.hold;
    return undefined;
  },
}));

const called = (command: string) => core.calls.filter((c) => c.command === command).map((c) => c.args);
const settle = () => new Promise((r) => setTimeout(r, 0));

describe("ViewerPeer without the WebView's WebRTC", () => {
  beforeEach(() => {
    core.calls = [];
    core.hold = null;
    vi.stubGlobal("RTCPeerConnection", undefined);
  });
  afterEach(() => vi.unstubAllGlobals());

  it("answers, trickles after the answer and shows the picture stream", async () => {
    const candidates: (WebCandidate | null)[] = [];
    const streams: unknown[] = [];
    const states: string[] = [];
    const peer = new ViewerPeer(
      { onStream: (s) => streams.push(s), onState: (s) => states.push(s), onStats: () => undefined, onCandidate: (c) => candidates.push(c) },
      { trickle: true, iceServers: [{ urls: ["stun:s"] }] },
    );
    const early = { candidate: "candidate:1 1 udp 1 10.0.0.1 5 typ host", sdpMid: "0", sdpMLineIndex: 0, usernameFragment: null };
    await peer.addRemoteCandidate(early);
    const answering = peer.answer("offer");
    core.emit({ t: "candidate", candidate: { ...early, candidate: "candidate:2 1 udp 1 1.2.3.4 5 typ srflx" } });
    core.emit({ t: "gatheringDone" });
    expect(candidates).toEqual([]);
    expect(await answering).toContain("answer");
    await settle();
    expect(candidates.map((c) => c?.candidate ?? null)).toEqual(["candidate:2 1 udp 1 1.2.3.4 5 typ srflx", null]);
    expect(called("native_viewer_candidate")).toEqual([{ id: 7, candidate: early.candidate }]);
    expect(streams[0]).toBeInstanceOf(NativePicture);

    core.emit({ t: "state", state: "connected", relayed: true });
    expect(states).toEqual(["connecting", "connected"]);
    expect(await peer.connectionType()).toBe("relay");
    peer.close();
    expect(called("native_viewer_close")).toEqual([{ id: 7 }]);
  });

  it("sends input in order, one call at a time", async () => {
    let release = () => undefined as void;
    core.hold = new Promise((r) => (release = r));
    const control: boolean[] = [];
    const peer = new ViewerPeer({ onStream: vi.fn(), onState: vi.fn(), onStats: vi.fn(), onControl: (on) => control.push(on) });
    await peer.answer("offer");
    core.emit({ t: "channel", label: "input", open: true });
    core.emit({ t: "message", label: "input", text: '{"t":"control","allowed":true}' });
    expect(control).toEqual([true]);
    for (const n of [1, 2, 3]) peer.sendInput({ n });
    await settle();
    expect(called("native_viewer_input")).toEqual([{ id: 7, messages: ['{"n":1}'] }]);
    release();
    await settle();
    expect(called("native_viewer_input")[1]).toEqual({ id: 7, messages: ['{"n":2}', '{"n":3}'] });
    core.emit({ t: "channel", label: "input", open: false });
    expect(control).toEqual([true, false]);
    peer.close();
  });

  it("carries files both ways and reports when there is room", async () => {
    let channel: RTCDataChannel | null = null;
    const peer = new ViewerPeer({ onStream: vi.fn(), onState: vi.fn(), onStats: vi.fn(), onFilesChannel: (c) => (channel = c) });
    await peer.answer("offer");
    core.emit({ t: "channel", label: "files", open: true });
    const files = channel! as RTCDataChannel;
    const got: unknown[] = [];
    const room = vi.fn();
    files.addEventListener("message", (e) => got.push(e.data));
    files.addEventListener("bufferedamountlow", room);
    const bytes = new Uint8Array([1, 2, 3]);
    files.send("{}");
    files.send(bytes);
    expect(files.bufferedAmount).toBe(5);
    await settle();
    expect(called("native_viewer_send_text")).toEqual([{ id: 7, text: "{}" }]);
    expect(called("native_viewer_send_bytes")).toEqual([bytes]);
    expect(files.bufferedAmount).toBe(0);
    expect(room).toHaveBeenCalledTimes(1);
    core.emit(new Uint8Array([9]).buffer);
    expect(got).toEqual([new Uint8Array([9]).buffer]);
    peer.close();
  });

  it("measures what arrives", async () => {
    vi.useFakeTimers();
    try {
      const seen: ViewerStats[] = [];
      const peer = new ViewerPeer({ onStream: vi.fn(), onState: vi.fn(), onStats: (s) => seen.push(s) });
      await peer.answer("offer");
      core.emit({ t: "state", state: "connected", relayed: false });
      const stats = { t: "stats", fps: 30, width: 1920, height: 1080, lossPercent: 2, jitterMs: 4, rttMs: 12, framesDropped: 0, decoder: "OpenH264", relayed: false };
      core.emit({ ...stats, bytesReceived: 0 });
      await vi.advanceTimersByTimeAsync(1000);
      core.emit({ ...stats, bytesReceived: 125_000 });
      await vi.advanceTimersByTimeAsync(1000);
      expect(seen[1]).toMatchObject({ fps: 30, width: 1920, rttMs: 12, decoder: "OpenH264" });
      expect(seen[1]?.bitrateKbps).toBeCloseTo(1000);
      expect(seen[1]?.lossPercent).toBeCloseTo(2);
      peer.close();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("pictures", () => {
  const packed = (width: number, height: number, y: number, u: number, v: number) => {
    const luma = width * height;
    const bytes = new Uint8Array(12 + (luma * 3) / 2);
    new DataView(bytes.buffer).setUint32(0, width, true);
    new DataView(bytes.buffer).setUint32(4, height, true);
    bytes.fill(y, 12, 12 + luma).fill(u, 12 + luma, 12 + (luma * 5) / 4).fill(v, 12 + (luma * 5) / 4);
    return bytes.buffer;
  };
  const colour = (y: number, u: number, v: number) => {
    const out = new Uint8ClampedArray(4 * 2 * 4);
    toRgba(parsePicture(packed(4, 2, y, u, v))!, out);
    return [...out.slice(0, 4)];
  };

  it("turns studio-range BT.709 into colours", () => {
    expect(colour(16, 128, 128)).toEqual([0, 0, 0, 255]);
    expect(colour(235, 128, 128)).toEqual([255, 255, 255, 255]);
    const [r, g, b] = colour(63, 102, 240); // red
    expect(r).toBeGreaterThan(250);
    expect(Math.max(g!, b!)).toBeLessThan(5);
  });

  it("refuses an empty or damaged picture", () => {
    expect(parsePicture(new ArrayBuffer(0))).toBeNull();
    expect(parsePicture(packed(4, 2, 0, 0, 0).slice(0, 20))).toBeNull();
  });
});
