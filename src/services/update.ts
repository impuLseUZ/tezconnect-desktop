import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call } from "./ipc";
import type { UpdateStatus } from "@/types";

export const updateService = {
  status: () => call<UpdateStatus>("get_update_status"),
  /** Checks the website now; the result arrives through `onStatus`. */
  check: () => call<void>("check_for_updates"),
  /** Opens the download link from the website's manifest in the browser. */
  openDownload: () => call<void>("open_update_download"),
  /** Downloads and installs the newer version; progress arrives through `onStatus`. */
  install: () => call<void>("install_update"),
  onStatus: (handler: (s: UpdateStatus) => void): Promise<UnlistenFn> =>
    listen<UpdateStatus>("update://status", (e) => handler(e.payload)),
};
