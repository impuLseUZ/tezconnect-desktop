import type { ViewerStats } from "@/lib/viewerPeer";

/** Per-second samples in one summary line. */
export const SAMPLES_PER_SUMMARY = 60;

/**
 * Viewer: folds the per-second receive statistics into one log line a minute, for long
 * checks (the one-hour soak test): steady frame rate, no growing delay, few drops.
 */
export class MinuteSummary {
  private samples: ViewerStats[] = [];

  /** Adds one second; returns the log line when a minute is complete. */
  add(stats: ViewerStats): string | null {
    this.samples.push(stats);
    if (this.samples.length < SAMPLES_PER_SUMMARY) return null;
    const s = this.samples;
    this.samples = [];
    const avg = (pick: (x: ViewerStats) => number) => s.reduce((sum, x) => sum + pick(x), 0) / s.length;
    const known = (pick: (x: ViewerStats) => number | null) => s.map(pick).filter((v): v is number => v != null);
    const rtt = known((x) => x.rttMs);
    const buffer = known((x) => x.bufferMs);
    const parts = [
      `fps_avg=${avg((x) => x.fps).toFixed(1)}`,
      `fps_min=${Math.min(...s.map((x) => x.fps)).toFixed(0)}`,
      `bitrate_kbps=${avg((x) => x.bitrateKbps).toFixed(0)}`,
      `loss_max=${Math.max(...s.map((x) => x.lossPercent)).toFixed(1)}`,
      `dropped=${s[s.length - 1]!.framesDropped - s[0]!.framesDropped}`,
      `buffer_ms=${buffer.length ? (buffer.reduce((a, b) => a + b, 0) / buffer.length).toFixed(0) : "-"}`,
      `rtt_ms=${rtt.length ? (rtt.reduce((a, b) => a + b, 0) / rtt.length).toFixed(0) : "-"}`,
    ];
    return `viewer UI: last minute ${parts.join(" ")}`;
  }

  reset(): void {
    this.samples = [];
  }
}
