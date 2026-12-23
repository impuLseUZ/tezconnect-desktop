import { describe, expect, it } from "vitest";
import { buttonName, isLocalShortcut, pictureRect, toFraction, wheelUnits } from "@/lib/remoteInput";
import { isClipboardText, MAX_CLIPBOARD_TEXT_BYTES, parseHostMessage } from "@/lib/viewerPeer";

describe("pictureRect", () => {
  it("letterboxes a wide picture in a tall element", () => {
    // 1600x900 picture in an 800x800 element: 800x450, 175 px bars above and below.
    expect(pictureRect({ left: 10, top: 20, width: 800, height: 800 }, 1600, 900, true)).toEqual({
      left: 10,
      top: 20 + 175,
      width: 800,
      height: 450,
    });
  });

  it("pillarboxes a tall picture in a wide element", () => {
    const r = pictureRect({ left: 0, top: 0, width: 1000, height: 500 }, 1000, 1000, true);
    expect(r).toEqual({ left: 250, top: 0, width: 500, height: 500 });
  });

  it("at 100 % the picture fills the element", () => {
    expect(pictureRect({ left: -40, top: -10, width: 2560, height: 1440 }, 2560, 1440, false)).toEqual({
      left: -40,
      top: -10,
      width: 2560,
      height: 1440,
    });
  });

  it("is unknown before the first frame", () => {
    expect(pictureRect({ left: 0, top: 0, width: 800, height: 600 }, 0, 0, true)).toBeNull();
  });
});

describe("toFraction", () => {
  const rect = { left: 100, top: 50, width: 400, height: 200 };
  it("maps corners and centre", () => {
    expect(toFraction(100, 50, rect)).toEqual({ x: 0, y: 0, inside: true });
    expect(toFraction(500, 250, rect)).toEqual({ x: 1, y: 1, inside: true });
    expect(toFraction(300, 150, rect)).toEqual({ x: 0.5, y: 0.5, inside: true });
  });
  it("clamps points over the black bars and says so", () => {
    expect(toFraction(50, 400, rect)).toEqual({ x: 0, y: 1, inside: false });
  });
});

describe("buttons, wheel and keys", () => {
  it("names the mouse buttons", () => {
    expect([0, 1, 2, 3, 4].map(buttonName)).toEqual(["left", "middle", "right", "back", "forward"]);
    expect(buttonName(7)).toBeNull();
  });

  it("turns one wheel notch down into -120", () => {
    expect(wheelUnits(100, 0)).toBe(-120); // pixels
    expect(wheelUnits(3, 1)).toBe(-120); // lines
    expect(wheelUnits(-200, 0)).toBe(240);
    expect(wheelUnits(0, 0) === 0).toBe(true);
  });

  it("keeps F11 for the viewer, sends everything else", () => {
    const k = (code: string, ctrlKey = false) => ({ code, ctrlKey, altKey: false, shiftKey: false, metaKey: false });
    expect(isLocalShortcut(k("F11"))).toBe(true);
    expect(isLocalShortcut(k("F11", true))).toBe(false);
    expect(isLocalShortcut(k("KeyW", true))).toBe(false);
    expect(isLocalShortcut(k("Escape"))).toBe(false);
  });
});

describe("parseHostMessage", () => {
  it("reads the password question and what became of the request", () => {
    const question = { salt: "0f".repeat(16), nonce: "a1".repeat(32), wrong: true, left: 3 };
    expect(parseHostMessage(JSON.stringify({ t: "passwordWanted", ...question }))).toEqual({ t: "passwordWanted", question });
    expect(parseHostMessage(JSON.stringify({ t: "passwordWanted", ...question, salt: "0f" }))).toBeNull();
    expect(parseHostMessage(JSON.stringify({ t: "passwordWanted", ...question, nonce: "x".repeat(64) }))).toBeNull();
    expect(parseHostMessage('{"t":"accessGranted"}')).toEqual({ t: "accessGranted" });
    expect(parseHostMessage('{"t":"accessRefused","reason":"wrongPassword"}')).toEqual({ t: "accessRefused", reason: "wrongPassword" });
    expect(parseHostMessage('{"t":"accessRefused","reason":"later"}')).toEqual({ t: "accessRefused", reason: "declined" });
  });

  it("reads the host's messages and ignores anything else", () => {
    expect(parseHostMessage('{"t":"control","allowed":true}')).toEqual({ t: "control", allowed: true });
    expect(parseHostMessage('{"t":"control","allowed":false}')).toEqual({ t: "control", allowed: false });
    expect(parseHostMessage('{"t":"inputRefused"}')).toEqual({ t: "inputRefused" });
    expect(parseHostMessage('{"t":"control","allowed":"yes"}')).toBeNull();
    expect(parseHostMessage('{"t":"other"}')).toBeNull();
    expect(parseHostMessage("not json")).toBeNull();
  });
});

describe("host hello", () => {
  it("reads the host's version and refuses odd ones", () => {
    expect(parseHostMessage('{"t":"hello","app":"0.2.0","features":["control"]}')).toEqual({
      t: "hello",
      app: "0.2.0",
      macHost: false,
      clipboard: false,
      files: false,
    });
    expect(parseHostMessage('{"t":"hello","app":"0.3.0","features":["control","macHost","clipboard","files"]}')).toEqual({
      t: "hello",
      app: "0.3.0",
      macHost: true,
      clipboard: true,
      files: true,
    });
    expect(parseHostMessage('{"t":"hello","app":"0.3.0","features":"macHost"}')).toEqual({
      t: "hello",
      app: "0.3.0",
      macHost: false,
      clipboard: false,
      files: false,
    });
    expect(parseHostMessage('{"t":"hello","app":"0 2"}')).toBeNull();
    expect(parseHostMessage('{"t":"hello"}')).toBeNull();
  });
});

describe("the host's monitors", () => {
  it("reads the list and refuses odd ones", () => {
    const list = [
      { width: 1920, height: 1080, primary: true },
      { width: 2560, height: 1440, primary: false },
    ];
    expect(parseHostMessage(JSON.stringify({ t: "monitors", list, current: 1 }))).toEqual({ t: "monitors", list, current: 1 });
    expect(parseHostMessage(JSON.stringify({ t: "monitors", list, current: null }))).toEqual({ t: "monitors", list, current: null });
    expect(parseHostMessage(JSON.stringify({ t: "monitors", list, current: 2 }))).toEqual({ t: "monitors", list, current: null });
    expect(parseHostMessage('{"t":"monitors","list":[{"width":0,"height":1,"primary":true}],"current":0}')).toBeNull();
    expect(parseHostMessage('{"t":"monitors","list":[null],"current":0}')).toBeNull();
    expect(parseHostMessage('{"t":"monitors","list":"x"}')).toBeNull();
    expect(parseHostMessage(JSON.stringify({ t: "monitors", list: Array(17).fill(list[0]), current: 0 }))).toBeNull();
  });
});

describe("clipboard text from the host", () => {
  it("takes plain text and refuses empty, NUL or too long text", () => {
    const text = "строка\t\"в кавычках\"\n";
    expect(parseHostMessage(JSON.stringify({ t: "clipboard", text }))).toEqual({ t: "clipboard", text });
    expect(parseHostMessage('{"t":"clipboard","text":""}')).toBeNull();
    expect(parseHostMessage('{"t":"clipboard","text":"a\\u0000b"}')).toBeNull();
    expect(parseHostMessage('{"t":"clipboard","text":5}')).toBeNull();
    expect(isClipboardText("a".repeat(MAX_CLIPBOARD_TEXT_BYTES))).toBe(true);
    expect(isClipboardText("a".repeat(MAX_CLIPBOARD_TEXT_BYTES + 1))).toBe(false);
    // Cyrillic letters are two bytes each in UTF-8.
    expect(isClipboardText("я".repeat(MAX_CLIPBOARD_TEXT_BYTES / 2 + 1))).toBe(false);
  });
});

describe("shortcuts from the menu", () => {
  it("presses in order and lets go in reverse", async () => {
    const { shortcutMessages, shortcutsFor } = await import("@/lib/remoteInput");
    expect(shortcutMessages({ label: "Alt+Tab", codes: ["AltLeft", "Tab"] })).toEqual([
      { t: "key", code: "AltLeft", down: true },
      { t: "key", code: "Tab", down: true },
      { t: "key", code: "Tab", down: false },
      { t: "key", code: "AltLeft", down: false },
    ]);
    expect(shortcutsFor(false).map((s) => s.label)).toContain("Win");
    expect(shortcutsFor(true).every((s) => s.codes[0] === "MetaLeft")).toBe(true);
  });
});

describe("Cmd as Ctrl", () => {
  it("turns the Mac's Cmd keys into Ctrl only when asked", async () => {
    const { remoteCode } = await import("@/lib/remoteInput");
    expect(remoteCode("MetaLeft", "cmdAsCtrl")).toBe("ControlLeft");
    expect(remoteCode("MetaRight", "cmdAsCtrl")).toBe("ControlRight");
    expect(remoteCode("ControlLeft", "cmdAsCtrl")).toBe("ControlLeft");
    expect(remoteCode("KeyC", "cmdAsCtrl")).toBe("KeyC");
    expect(remoteCode("MetaLeft", "asIs")).toBe("MetaLeft");
    expect(remoteCode("ControlLeft", "ctrlAsCmd")).toBe("MetaLeft");
    expect(remoteCode("ControlRight", "ctrlAsCmd")).toBe("MetaRight");
    expect(remoteCode("MetaLeft", "ctrlAsCmd")).toBe("ControlLeft");
    expect(remoteCode("KeyC", "ctrlAsCmd")).toBe("KeyC");
  });

  it("picks the key mode from both sides", async () => {
    const { keyMode } = await import("@/lib/remoteInput");
    expect(keyMode(false, false, true)).toBe("asIs");
    expect(keyMode(true, true, true)).toBe("asIs");
    expect(keyMode(false, true, true)).toBe("ctrlAsCmd");
    expect(keyMode(false, true, false)).toBe("ctrlAsCmd");
    expect(keyMode(true, false, true)).toBe("cmdAsCtrl");
    expect(keyMode(true, false, false)).toBe("asIs");
  });
});
