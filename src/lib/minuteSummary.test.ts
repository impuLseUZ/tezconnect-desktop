import { describe, expect, it } from "vitest";
import { MinuteSummary, SAMPLES_PER_SUMMARY } from "@/lib/minuteSummary";
import type { ViewerStats } from "@/lib/viewerPeer";

const base: ViewerStats = {
  fps: 30,
  width: 2560,
  height: 1440,
  bitrateKbps: 4000,
  rttMs: 20,
  lossPercent: 0,
  jitterMs: 2,
  bufferMs: 24,
  decoder: null,
  framesDropped: 0,
};

describe("MinuteSummary", () => {
  it("gives one line per minute of samples", () => {
    const summary = new MinuteSummary();
    let line: string | null = null;
    for (let i = 0; i < SAMPLES_PER_SUMMARY; i++) {
      line = summary.add({ ...base, fps: i === 7 ? 11 : 30, lossPercent: i === 3 ? 2.5 : 0, framesDropped: i });
      if (i < SAMPLES_PER_SUMMARY - 1) expect(line).toBeNull();
    }
    expect(line).toContain("fps_min=11");
    expect(line).toContain("loss_max=2.5");
    expect(line).toContain("dropped=59");
    expect(line).toContain("bitrate_kbps=4000");
    expect(line).toContain("rtt_ms=20");
    expect(summary.add(base)).toBeNull();
  });
});
