import { call } from "./ipc";
import type { AppInfo, LogTail } from "@/types";

export const appService = {
  info: () => call<AppInfo>("get_app_info"),
  openLogDir: () => call<void>("open_log_dir"),
  pickLogDir: () => call<string | null>("pick_log_dir"),
  readLog: () => call<LogTail>("read_log"),
  /** Adds a diagnostic note from the interface to the log; never fails loudly. */
  logEvent: (message: string) => call<void>("log_ui_event", { message }).catch(() => undefined),
};
