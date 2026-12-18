import { describe, expect, it } from "vitest";
import { compareVersions, versionNotice } from "@/lib/version";

describe("compareVersions", () => {
  it("orders by numeric parts, not as text", () => {
    expect(compareVersions("0.2.0", "0.10.0")).toBeLessThan(0);
    expect(compareVersions("1.0.0", "0.9.9")).toBeGreaterThan(0);
    expect(compareVersions("0.2", "0.2.0")).toBe(0);
    expect(compareVersions("0.2.0", "0.2.0")).toBe(0);
  });
  it("puts a pre-release before the release and ignores build metadata", () => {
    expect(compareVersions("1.0.0-beta.2", "1.0.0")).toBeLessThan(0);
    expect(compareVersions("1.0.0", "1.0.0-rc.1")).toBeGreaterThan(0);
    expect(compareVersions("1.0.0+20261217", "1.0.0")).toBe(0);
  });
});

describe("versionNotice", () => {
  it("asks the older side to update and tells the newer side", () => {
    expect(versionNotice("0.2.0", "0.3.0", false)).toEqual({ kind: "mineOlder", mine: "0.2.0", theirs: "0.3.0" });
    expect(versionNotice("0.3.0", "0.2.0", false)).toEqual({ kind: "theirsOlder", mine: "0.3.0", theirs: "0.2.0" });
    expect(versionNotice("0.2.0", "0.2.0", true)).toBeNull();
  });
  it("waits for the hello, then assumes a version that sends none", () => {
    expect(versionNotice("0.2.0", null, false)).toBeNull();
    expect(versionNotice("0.2.0", null, true)).toEqual({ kind: "theirsUnknown" });
  });
});
