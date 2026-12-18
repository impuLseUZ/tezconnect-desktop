import { describe, expect, it } from "vitest";
import { FRAME_HEADER_LEN, parseVideoPacket } from "./videoPacket";

describe("parseVideoPacket", () => {
  it("reads flags, timestamp and payload", () => {
    const buf = new ArrayBuffer(FRAME_HEADER_LEN + 3);
    const view = new DataView(buf);
    view.setUint8(0, 1);
    view.setBigInt64(4, 1_234_567n, true);
    new Uint8Array(buf, FRAME_HEADER_LEN).set([0x65, 0x88, 0x84]);
    const p = parseVideoPacket(buf);
    expect(p?.keyframe).toBe(true);
    expect(p?.ptsUs).toBe(1_234_567);
    expect(Array.from(p?.data ?? [])).toEqual([0x65, 0x88, 0x84]);
  });

  it("rejects packets without payload", () => {
    expect(parseVideoPacket(new ArrayBuffer(FRAME_HEADER_LEN))).toBeNull();
  });
});
