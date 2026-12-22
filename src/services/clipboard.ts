import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call } from "@/services/ipc";

export async function copyText(text: string): Promise<void> {
  await navigator.clipboard.writeText(text);
}

/** Something new copied on this computer while sharing is on (src-tauri/src/clipboard). */
export type Copied = { kind: "text"; text: string } | { kind: "tooLarge" };

/** The viewer's side of the shared clipboard; the host's side runs in Rust. */
export const clipboardService = {
  /** On while the host allows control; returns whether it is on (the setting may be off). */
  setSharing: (on: boolean) => call<boolean>("set_clipboard_sharing", { on }),
  /** Text the host copied, for the clipboard here. */
  write: (text: string) => call<void>("write_clipboard", { text }),
  onCopied: (handler: (copied: Copied) => void): Promise<UnlistenFn> =>
    listen<Copied>("clipboard://copied", (e) => handler(e.payload)),
};
