/**
 * Viewer side of remote control: turns mouse, wheel and keyboard events over the remote
 * picture into messages for the host's `input` data channel (src-tauri/src/input/protocol.rs).
 *
 * Positions travel as fractions (0..1) of the picture, so the window size, the zoom and
 * this screen's DPI do not matter. Keys travel as `KeyboardEvent.code` (the physical
 * key), so the host's own keyboard layout decides what is typed.
 */

export type InputButton = "left" | "middle" | "right" | "back" | "forward";

export type InputMessage =
  | { t: "move"; x: number; y: number }
  | { t: "button"; b: InputButton; down: boolean; x: number; y: number }
  | { t: "wheel"; dx: number; dy: number }
  | { t: "key"; code: string; down: boolean }
  | { t: "release" }
  | { t: "clipboard"; text: string }
  | { t: "monitor"; index: number };

/** Where the picture is drawn, in client pixels. */
export interface PictureRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** One wheel notch in Windows units. */
const WHEEL_NOTCH = 120;
/** Chromium reports one notch of a regular wheel as 100 pixels. */
const PIXELS_PER_NOTCH = 100;
const LINES_PER_NOTCH = 3;

/**
 * The picture inside a `<video>` element. With `object-fit: contain` ("fit") the frame
 * is letterboxed in the middle of the element; at "100%" it fills the element.
 */
export function pictureRect(
  element: { left: number; top: number; width: number; height: number },
  videoWidth: number,
  videoHeight: number,
  contain: boolean,
): PictureRect | null {
  if (!videoWidth || !videoHeight || element.width <= 0 || element.height <= 0) return null;
  if (!contain) return { left: element.left, top: element.top, width: element.width, height: element.height };
  const scale = Math.min(element.width / videoWidth, element.height / videoHeight);
  const width = videoWidth * scale;
  const height = videoHeight * scale;
  return {
    left: element.left + (element.width - width) / 2,
    top: element.top + (element.height - height) / 2,
    width,
    height,
  };
}

/** Fractions of the picture at a client point; `inside` is false over the black bars. */
export function toFraction(clientX: number, clientY: number, rect: PictureRect): { x: number; y: number; inside: boolean } {
  const fx = (clientX - rect.left) / rect.width;
  const fy = (clientY - rect.top) / rect.height;
  const inside = fx >= 0 && fx <= 1 && fy >= 0 && fy <= 1;
  const clamp = (v: number) => Math.min(1, Math.max(0, v));
  return { x: clamp(fx), y: clamp(fy), inside };
}

/** `MouseEvent.button` → the protocol's name; null for buttons that are not sent. */
export function buttonName(button: number): InputButton | null {
  return (["left", "middle", "right", "back", "forward"] as const)[button] ?? null;
}

/**
 * Wheel distance in Windows units (positive = up / right), from a `WheelEvent`.
 * Browsers report down/right as positive, Windows the other way round.
 */
export function wheelUnits(delta: number, deltaMode: number): number {
  const notches =
    deltaMode === 1 ? delta / LINES_PER_NOTCH : deltaMode === 2 ? delta * 3 : delta / PIXELS_PER_NOTCH;
  return -Math.round(notches * WHEEL_NOTCH);
}

/** Whether the system's own keys can be sent too: only Windows lets us take them (`input/grab.rs`). */
export function canSendSystemKeys(): boolean {
  return typeof navigator !== "undefined" && /Win/i.test(navigator.platform || navigator.userAgent);
}

/** Whether this viewer runs on a Mac (its Cmd key is `MetaLeft`/`MetaRight`). */
export function isMacViewer(): boolean {
  return typeof navigator !== "undefined" && /Mac/i.test(navigator.platform || navigator.userAgent);
}

/**
 * How modifier keys travel:
 * - `cmdAsCtrl`: a Mac viewing a PC — Cmd is sent as Ctrl, so Cmd+C copies there.
 * - `ctrlAsCmd`: a PC viewing a Mac — Ctrl and the Windows key swap places, so Ctrl+C
 *   copies on the Mac and the Windows key still reaches the Mac's Ctrl.
 * - `asIs`: same kind of computer on both sides.
 */
export type KeyMode = "asIs" | "cmdAsCtrl" | "ctrlAsCmd";

/** The mode for this viewer and host; `cmdAsCtrl` is the Mac viewer's setting. */
export function keyMode(macViewer: boolean, macHost: boolean, cmdAsCtrl: boolean): KeyMode {
  if (macViewer === macHost) return "asIs";
  if (macHost) return "ctrlAsCmd";
  return cmdAsCtrl ? "cmdAsCtrl" : "asIs";
}

const SWAPS: Record<Exclude<KeyMode, "asIs">, Record<string, string>> = {
  cmdAsCtrl: { MetaLeft: "ControlLeft", MetaRight: "ControlRight" },
  ctrlAsCmd: { ControlLeft: "MetaLeft", ControlRight: "MetaRight", MetaLeft: "ControlLeft", MetaRight: "ControlRight" },
};

/** The key to send for a physical key (`KeyboardEvent.code`). */
export function remoteCode(code: string, mode: KeyMode): string {
  if (mode === "asIs") return code;
  return SWAPS[mode][code] ?? code;
}

/** Keys the viewer keeps for itself even while controlling. */
export function isLocalShortcut(e: Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): boolean {
  // F11 would toggle the WebView's own full screen; the toolbar has a button for that.
  return e.code === "F11" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
}

/** A shortcut the toolbar can press on the other computer. */
export interface Shortcut {
  /** As people write it; the same in every language. */
  label: string;
  /** Pressed in this order, let go in reverse. */
  codes: string[];
}

/** System shortcuts worth a menu: ones this computer may keep for itself. */
export function shortcutsFor(macHost: boolean): Shortcut[] {
  return macHost
    ? [
        { label: "Cmd+Tab", codes: ["MetaLeft", "Tab"] },
        { label: "Cmd+Space", codes: ["MetaLeft", "Space"] },
        { label: "Cmd+Option+Esc", codes: ["MetaLeft", "AltLeft", "Escape"] },
      ]
    : [
        { label: "Win", codes: ["MetaLeft"] },
        { label: "Alt+Tab", codes: ["AltLeft", "Tab"] },
        { label: "Win+D", codes: ["MetaLeft", "KeyD"] },
        { label: "Win+R", codes: ["MetaLeft", "KeyR"] },
        { label: "Ctrl+Shift+Esc", codes: ["ControlLeft", "ShiftLeft", "Escape"] },
        { label: "Alt+F4", codes: ["AltLeft", "F4"] },
      ];
}

/** The messages that press a shortcut and let it go. */
export function shortcutMessages({ codes }: Shortcut): InputMessage[] {
  return [
    ...codes.map((code) => ({ t: "key" as const, code, down: true })),
    ...[...codes].reverse().map((code) => ({ t: "key" as const, code, down: false })),
  ];
}

/** What the position of the pointer over the picture is worked out from. */
export type PictureElement = Pick<HTMLVideoElement, "getBoundingClientRect" | "videoWidth" | "videoHeight">;

interface Target {
  /** The focusable area around the picture; receives keyboard and pointer events. */
  stage: HTMLElement;
  video: PictureElement;
  /** Whether the picture is letterboxed ("fit") rather than shown at 100 %. */
  contain: () => boolean;
  /** How modifier keys travel (Cmd and Ctrl between a Mac and a PC). */
  keyMode?: () => KeyMode;
  /**
   * Asks for the whole keyboard (or gives it back) as the picture gains and loses the
   * focus; the keys then arrive through {@link RemoteInput.captured}.
   */
  capture?: (on: boolean) => void;
}

/**
 * Listens on the session view while control is allowed and sends input. Tracks what is
 * held locally so it can tell the host to let go when this window loses focus.
 */
export class RemoteInput {
  private readonly cleanups: (() => void)[] = [];
  private pendingMove: { x: number; y: number } | null = null;
  private moveFrame = 0;
  private wheelX = 0;
  private wheelY = 0;
  private wheelFrame = 0;
  private held = new Set<string>();
  private focused = false;

  constructor(
    private readonly target: Target,
    private readonly send: (message: InputMessage) => void,
  ) {
    const { stage } = target;
    this.on(stage, "pointermove", (e) => this.onPointerMove(e as PointerEvent));
    this.on(stage, "pointerdown", (e) => this.onPointer(e as PointerEvent, true));
    this.on(stage, "pointerup", (e) => this.onPointer(e as PointerEvent, false));
    this.on(stage, "pointercancel", () => this.releaseAll());
    this.on(stage, "contextmenu", (e) => e.preventDefault());
    // Not passive: the page itself must not scroll or zoom.
    this.on(stage, "wheel", (e) => this.onWheel(e as WheelEvent), { passive: false });
    this.on(stage, "keydown", (e) => this.onKey(e as KeyboardEvent, true));
    this.on(stage, "keyup", (e) => this.onKey(e as KeyboardEvent, false));
    this.on(stage, "focus", () => this.setFocused(true));
    this.on(stage, "blur", () => this.setFocused(false));
    this.on(window, "blur", () => this.setFocused(false));
    this.on(window, "focus", () => this.setFocused(document.activeElement === stage));
    this.on(document, "visibilitychange", () => {
      if (document.visibilityState !== "visible") this.releaseAll();
    });
    if (document.activeElement === stage && document.hasFocus()) this.setFocused(true);
  }

  private setFocused(focused: boolean) {
    if (!focused) this.releaseAll();
    if (focused === this.focused) return;
    this.focused = focused;
    this.target.capture?.(focused);
  }

  /** A key the hook took from this computer (src-tauri/src/input/grab.rs). */
  captured = (code: string, down: boolean) => {
    // A press that was still on its way when the focus left must not stay held there.
    if (down && !this.focused) return;
    this.key(code, down);
  };

  /** Stops listening and lets go of anything held. */
  dispose(): void {
    this.setFocused(false);
    cancelAnimationFrame(this.moveFrame);
    cancelAnimationFrame(this.wheelFrame);
    this.cleanups.splice(0).forEach((c) => c());
  }

  private on(target: EventTarget, type: string, handler: (e: Event) => void, options?: AddEventListenerOptions) {
    target.addEventListener(type, handler, options);
    this.cleanups.push(() => target.removeEventListener(type, handler, options));
  }

  private locate(e: MouseEvent) {
    const { video, contain } = this.target;
    const rect = pictureRect(video.getBoundingClientRect(), video.videoWidth, video.videoHeight, contain());
    return rect ? toFraction(e.clientX, e.clientY, rect) : null;
  }

  private onPointerMove(e: PointerEvent) {
    if (e.pointerType === "touch") return;
    const at = this.locate(e);
    // Outside the picture only a drag (a button held) keeps reporting.
    if (!at || (!at.inside && this.heldButtons() === 0)) return;
    this.pendingMove = { x: at.x, y: at.y };
    // At most one move per frame.
    if (!this.moveFrame) {
      this.moveFrame = requestAnimationFrame(() => {
        this.moveFrame = 0;
        if (this.pendingMove) this.send({ t: "move", ...this.pendingMove });
        this.pendingMove = null;
      });
    }
  }

  private onPointer(e: PointerEvent, down: boolean) {
    if (e.pointerType === "touch") return;
    const b = buttonName(e.button);
    const at = this.locate(e);
    if (!b || !at) return;
    if (down) {
      if (!at.inside) return;
      this.target.stage.focus({ preventScroll: true });
      // Keep receiving the drag when it leaves the picture or the window.
      this.target.stage.setPointerCapture?.(e.pointerId);
      this.held.add(`b:${b}`);
    } else {
      if (!this.held.delete(`b:${b}`)) return;
    }
    e.preventDefault();
    this.flushMove();
    this.send({ t: "button", b, down, x: at.x, y: at.y });
  }

  private onWheel(e: WheelEvent) {
    e.preventDefault();
    this.wheelX += -wheelUnits(e.deltaX, e.deltaMode);
    this.wheelY += wheelUnits(e.deltaY, e.deltaMode);
    if (!this.wheelFrame) {
      this.wheelFrame = requestAnimationFrame(() => {
        this.wheelFrame = 0;
        const dx = Math.round(this.wheelX);
        const dy = Math.round(this.wheelY);
        this.wheelX = this.wheelY = 0;
        if (dx || dy) this.send({ t: "wheel", dx, dy });
      });
    }
  }

  private onKey(e: KeyboardEvent, down: boolean) {
    if (!e.code || e.isComposing || isLocalShortcut(e)) return;
    // Everything else belongs to the remote computer (Tab, Esc, Ctrl+W, …).
    e.preventDefault();
    e.stopPropagation();
    this.key(e.code, down);
  }

  private key(physical: string, down: boolean) {
    const code = remoteCode(physical, this.target.keyMode?.() ?? "asIs");
    if (down) {
      this.held.add(`k:${code}`);
    } else if (!this.held.delete(`k:${code}`)) {
      return;
    }
    this.send({ t: "key", code, down });
  }

  private flushMove() {
    if (this.pendingMove) {
      this.send({ t: "move", ...this.pendingMove });
      this.pendingMove = null;
    }
  }

  private heldButtons(): number {
    let n = 0;
    this.held.forEach((h) => {
      if (h.startsWith("b:")) n++;
    });
    return n;
  }

  private releaseAll() {
    if (this.held.size === 0) return;
    this.held.clear();
    this.send({ t: "release" });
  }
}
