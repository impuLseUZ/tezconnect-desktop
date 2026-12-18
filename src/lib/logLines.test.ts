import { describe, expect, it } from "vitest";
import { isImportant, matchesQuery, parseLogLine } from "@/lib/logLines";

describe("parseLogLine", () => {
  it("splits a tracing line into time, level, area and message", () => {
    const raw =
      "2026-12-05T11:33:38.537072Z  INFO nexdesk_lib::webrtc::host: TURN relay ready transport=\"udp\" relay=93.184.216.34:55416";
    const line = parseLogLine(raw, 3);
    expect(line.index).toBe(3);
    expect(line.level).toBe("INFO");
    expect(line.area).toBe("webrtc::host");
    expect(line.message).toBe('TURN relay ready transport="udp" relay=93.184.216.34:55416');
    expect(line.time).toMatch(/^\d{2}:\d{2}:\d{2}$/);
    expect(isImportant(line)).toBe(false);
  });

  it("marks warnings and errors as important", () => {
    const warn = parseLogLine("2026-12-05T11:34:00.538745Z  WARN nexdesk_lib::webrtc::host: cannot reach the TURN server", 0);
    expect(warn.level).toBe("WARN");
    expect(isImportant(warn)).toBe(true);
  });

  it("keeps lines it cannot split as plain text", () => {
    const line = parseLogLine("  continuation of a long message", 7);
    expect(line.level).toBeNull();
    expect(line.time).toBeNull();
    expect(line.message).toBe("  continuation of a long message");
  });
});

describe("matchesQuery", () => {
  const line = parseLogLine("2026-12-05T11:33:39.377903Z  INFO nexdesk_lib::webrtc::host: ICE state state=Connected", 0);
  it("ignores case and surrounding spaces", () => {
    expect(matchesQuery(line, "  ice STATE ")).toBe(true);
    expect(matchesQuery(line, "")).toBe(true);
    expect(matchesQuery(line, "relay")).toBe(false);
  });
});
