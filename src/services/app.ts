import { call } from "./ipc";
import type { AppInfo, HostPermission, HostPermissions, LogTail } from "@/types";

export const appService = {
  info: () => call<AppInfo>("get_app_info"),
  openLogDir: () => call<void>("open_log_dir"),
  pickLogDir: () => call<string | null>("pick_log_dir"),
  readLog: () => call<LogTail>("read_log"),
  /** Adds a diagnostic note from the interface to the log; never fails loudly. */
  logEvent: (message: string) => call<void>("log_ui_event", { message }).catch(() => undefined),
  /** macOS permissions hosting needs; null where there are none (Windows). */
  hostPermissions: () => call<HostPermissions | null>("get_host_permissions"),
  requestHostPermission: (permission: HostPermission) => call<void>("request_host_permission", { permission }),
};
