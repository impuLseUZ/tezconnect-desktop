import { describe, expect, it } from "vitest";
import { isReloadKey } from "@/lib/pageGuards";

const key = (over: Partial<Parameters<typeof isReloadKey>[0]>) =>
  isReloadKey({ key: "", code: "", ctrlKey: false, metaKey: false, altKey: false, ...over });

describe("isReloadKey", () => {
  it("catches every way to reload the window", () => {
    expect(key({ key: "F5", code: "F5" })).toBe(true);
    expect(key({ key: "F5", code: "F5", ctrlKey: true })).toBe(true);
    expect(key({ key: "r", code: "KeyR", ctrlKey: true })).toBe(true);
    expect(key({ key: "R", code: "KeyR", metaKey: true })).toBe(true);
    // Russian layout: the same physical key gives another letter.
    expect(key({ key: "к", code: "KeyR", ctrlKey: true })).toBe(true);
  });
  it("leaves typing and other shortcuts alone", () => {
    expect(key({ key: "r", code: "KeyR" })).toBe(false);
    expect(key({ key: "c", code: "KeyC", ctrlKey: true })).toBe(false);
    // Ctrl+Alt is AltGr on some keyboards.
    expect(key({ key: "r", code: "KeyR", ctrlKey: true, altKey: true })).toBe(false);
  });
});
