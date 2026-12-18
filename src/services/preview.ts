import { Channel } from "@tauri-apps/api/core";
import { call } from "./ipc";
import type { MonitorInfo, PreviewEvent } from "@/types";

export const previewService = {
  monitors: () => call<MonitorInfo[]>("list_monitors"),
  /** Starts capture + encoding; binary frames and JSON events arrive on the callbacks. */
  start: (monitorId: string | null, onFrame: (packet: ArrayBuffer) => void, onEvent: (e: PreviewEvent) => void) => {
    const frames = new Channel<ArrayBuffer>();
    frames.onmessage = onFrame;
    const events = new Channel<PreviewEvent>();
    events.onmessage = onEvent;
    return call<void>("start_preview", { monitorId, frames, events });
  },
  stop: () => call<void>("stop_preview"),
  requestKeyframe: () => call<void>("request_preview_keyframe"),
};
