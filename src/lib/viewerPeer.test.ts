import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WebCandidate } from "@/types";
import { ViewerPeer, connectionTypeOf, isHiddenCandidate, stripHiddenCandidates } from "./viewerPeer";

describe("stripHiddenCandidates", () => {
  it("drops mDNS-hidden candidates and keeps real addresses", () => {
    const sdp = [
      "v=0",
      "a=candidate:1 1 udp 2122260223 4f2c1d2e-1a2b-4c3d-9e8f-001122334455.local 54321 typ host generation 0",
      "a=candidate:2 1 udp 2122260223 192.168.1.7 54322 typ host generation 0",
      "a=end-of-candidates",
      "",
    ].join("\r\n");
    const out = stripHiddenCandidates(sdp);
    expect(out).not.toContain(".local");
    expect(out).toContain("192.168.1.7 54322");
    expect(out).toContain("a=end-of-candidates");
    expect(out.endsWith("\r\n")).toBe(true);
  });
});

describe("connectionTypeOf", () => {
  const candidates = (localType: string, remoteType: string) => [
    { id: "L", type: "local-candidate", candidateType: localType },
    { id: "R", type: "remote-candidate", candidateType: remoteType },
    { id: "P", type: "candidate-pair", localCandidateId: "L", remoteCandidateId: "R", state: "succeeded" },
  ];

  it("reads the transport's selected pair", () => {
    const stats = [...candidates("srflx", "host"), { id: "T", type: "transport", selectedCandidatePairId: "P" }];
    expect(connectionTypeOf(stats)).toBe("direct");
  });

  it("reports relay when either side is a TURN relay", () => {
    const stats = [...candidates("relay", "srflx"), { id: "T", type: "transport", selectedCandidatePairId: "P" }];
    expect(connectionTypeOf(stats)).toBe("relay");
  });

  it("falls back to the pair marked as selected", () => {
    const stats = candidates("host", "relay").map((s) => (s.id === "P" ? { ...s, selected: true } : s));
    expect(connectionTypeOf(stats)).toBe("relay");
  });

  it("is unknown without a selected pair", () => {
    expect(connectionTypeOf(candidates("host", "host"))).toBe("unknown");
  });
});

describe("isHiddenCandidate", () => {
  it("recognises mDNS names only", () => {
    expect(isHiddenCandidate("candidate:1 1 udp 1 4f2c1d2e-1a2b-4c3d-9e8f-001122334455.local 5 typ host")).toBe(true);
    expect(isHiddenCandidate("candidate:2 1 udp 1 93.184.216.34 5 typ relay")).toBe(false);
  });
});

/** Enough of RTCPeerConnection for the trickle logic. */
class FakePeerConnection {
  static last: FakePeerConnection | null = null;
  readonly config: RTCConfiguration;
  remoteDescription: RTCSessionDescriptionInit | null = null;
  localDescription: RTCSessionDescriptionInit | null = null;
  iceGatheringState: RTCIceGatheringState = "new";
  connectionState: RTCPeerConnectionState = "new";
  added: RTCIceCandidateInit[] = [];
  /** Resolves `setRemoteDescription` when the test says so. */
  releaseRemote: (() => void) | null = null;
  holdRemote = false;
  private listeners = new Map<string, ((e: unknown) => void)[]>();

  constructor(config: RTCConfiguration) {
    this.config = config;
    FakePeerConnection.last = this;
  }
  addEventListener(type: string, fn: (e: unknown) => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);
  }
  emit(type: string, event: unknown) {
    for (const fn of this.listeners.get(type) ?? []) fn(event);
  }
  async setRemoteDescription(d: RTCSessionDescriptionInit) {
    if (this.holdRemote) await new Promise<void>((r) => (this.releaseRemote = r));
    this.remoteDescription = d;
  }
  async createAnswer() {
    return { type: "answer" as const, sdp: "v=0\r\na=ice-ufrag:abcd\r\n" };
  }
  async setLocalDescription(d: RTCSessionDescriptionInit) {
    this.localDescription = d;
  }
  async addIceCandidate(c: RTCIceCandidateInit) {
    this.added.push(c);
  }
  getConfiguration() {
    return this.config;
  }
  setConfiguration(c: RTCConfiguration) {
    Object.assign(this.config, c);
  }
  close() {}
}

describe("ViewerPeer trickle", () => {
  const handlers = (onCandidate?: (c: WebCandidate | null) => void) => ({
    onStream: () => undefined,
    onState: () => undefined,
    onStats: () => undefined,
    onCandidate,
  });

  beforeEach(() => {
    vi.stubGlobal("RTCPeerConnection", FakePeerConnection);
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("answers without waiting for gathering and trickles real candidates", async () => {
    const sent: (WebCandidate | null)[] = [];
    const peer = new ViewerPeer(handlers((c) => sent.push(c)), {
      iceServers: [{ urls: ["stun:x"] }],
      trickle: true,
    });
    const pc = FakePeerConnection.last!;
    const answer = await peer.answer("v=0\r\n");
    expect(answer).toContain("a=ice-ufrag:abcd");
    pc.emit("icecandidate", {
      candidate: { candidate: "candidate:1 1 udp 1 4f2c1d2e-1a2b-4c3d-9e8f-001122334455.local 5 typ host", sdpMid: "0", sdpMLineIndex: 0, usernameFragment: "u" },
    });
    pc.emit("icecandidate", {
      candidate: { candidate: "candidate:2 1 udp 1 93.184.216.34 50000 typ relay", sdpMid: "0", sdpMLineIndex: 0, usernameFragment: "u" },
    });
    pc.emit("icecandidate", { candidate: null });
    expect(sent).toEqual([
      { candidate: "candidate:2 1 udp 1 93.184.216.34 50000 typ relay", sdpMid: "0", sdpMLineIndex: 0, usernameFragment: "u" },
      null,
    ]);
    peer.close();
  });

  it("keeps host candidates until their offer is applied", async () => {
    const peer = new ViewerPeer(handlers(), { trickle: true });
    const pc = FakePeerConnection.last!;
    const early = { candidate: "candidate:1 1 udp 1 1.2.3.4 49108 typ srflx" };
    await peer.addRemoteCandidate(early);
    expect(pc.added).toEqual([]);
    await peer.answer("v=0\r\n");
    expect(pc.added).toEqual([early]);

    // ICE restart: candidates of the new offer arrive while it is being applied.
    pc.holdRemote = true;
    const restarted = peer.answer("v=0\r\na=ice-ufrag:new\r\n");
    const late = { candidate: "candidate:3 1 udp 1 93.184.216.34 51000 typ relay", usernameFragment: "new" };
    await peer.addRemoteCandidate(late);
    expect(pc.added).toEqual([early]);
    pc.releaseRemote!();
    await restarted;
    expect(pc.added).toEqual([early, late]);
    peer.close();
  });

  it("uses relay-only transport policy when asked", () => {
    const peer = new ViewerPeer(handlers(), { relayOnly: true });
    expect(FakePeerConnection.last!.config.iceTransportPolicy).toBe("relay");
    peer.close();
    const normal = new ViewerPeer(handlers());
    expect(FakePeerConnection.last!.config.iceTransportPolicy).toBe("all");
    normal.close();
  });

  it("does not trickle on the LAN", async () => {
    const sent: (WebCandidate | null)[] = [];
    const peer = new ViewerPeer(handlers((c) => sent.push(c)));
    const pc = FakePeerConnection.last!;
    pc.iceGatheringState = "complete";
    await peer.answer("v=0\r\n");
    pc.emit("icecandidate", { candidate: { candidate: "candidate:2 1 udp 1 192.168.1.7 5 typ host" } });
    expect(sent).toEqual([]);
    peer.close();
  });
});
