import { describe, expect, it } from "vitest";
import { digitCount, formatBytes, formatDuration, groupRemoteIdInput } from "./format";

describe("groupRemoteIdInput", () => {
  it("groups digits by three while typing", () => {
    expect(groupRemoteIdInput("8")).toBe("8");
    expect(groupRemoteIdInput("8392")).toBe("839 2");
    expect(groupRemoteIdInput("839245761")).toBe("839 245 761");
  });
  it("drops non-digits and caps at nine digits", () => {
    expect(groupRemoteIdInput("839-245-761-999")).toBe("839 245 761");
    expect(groupRemoteIdInput("abc")).toBe("");
    expect(digitCount("839 245 7")).toBe(7);
  });
});

describe("formatDuration", () => {
  it("formats seconds, minutes and hours", () => {
    expect(formatDuration(42_000, "en")).toBe("42 s");
    expect(formatDuration(192_000, "en")).toBe("3 min 12 s");
    expect(formatDuration(3_840_000, "en")).toBe("1 h 04 min");
    expect(formatDuration(-5, "en")).toBe("0 s");
    expect(formatDuration(192_000, "uz")).toBe("3 daq. 12 son.");
    expect(formatDuration(3_840_000, "ru")).toBe("1 ч 04 мин");
  });
});

describe("formatBytes", () => {
  it("formats memory sizes", () => {
    expect(formatBytes(16 * 1024 ** 3)).toBe("16 GB");
    expect(formatBytes(1.5 * 1024 ** 3)).toBe("1.5 GB");
    expect(formatBytes(0)).toBe("—");
  });
});

describe("session formatting", () => {
  it("formats clocks, IDs and bitrates", async () => {
    const { formatClock, formatRemoteId, formatBitrate } = await import("./format");
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(247_000)).toBe("4:07");
    expect(formatClock(3_765_000)).toBe("1:02:45");
    expect(formatRemoteId("839245761")).toBe("839 245 761");
    expect(formatRemoteId(null)).toBe("");
    expect(formatBitrate(640)).toBe("640 kbit/s");
    expect(formatBitrate(4210)).toBe("4.2 Mbit/s");
  });
});

describe("dates in Uzbek", () => {
  it("formats dates and times without relying on ICU data", async () => {
    const { formatDate, formatTime, relativeDay } = await import("./format");
    const ms = new Date(2026, 11, 3, 9, 5).getTime();
    expect(formatDate(ms, "uz")).toBe("3-dekabr, 2026");
    expect(formatTime(ms, "uz")).toBe("09:05");
    expect(relativeDay(ms, new Date(2026, 11, 3, 23, 0).getTime())).toBe("today");
    expect(relativeDay(ms, new Date(2026, 11, 4, 1, 0).getTime())).toBe("yesterday");
    expect(relativeDay(ms, new Date(2026, 11, 6).getTime())).toBeNull();
  });
});
