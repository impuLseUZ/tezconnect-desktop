import { call } from "./ipc";
import type { AppInfo, HostPermission, HostPermissions, LogTail, ServiceState } from "@/types";

export const appService = {
  info: () => call<AppInfo>("get_app_info"),
  openLogDir: () => call<void>("open_log_dir"),
  /** Opens the website or the feedback chat in the browser; the program knows the addresses. */
  openLink: (link: "website" | "feedback") => call<void>("open_link", { link }),
  pickLogDir: () => call<string | null>("pick_log_dir"),
  readLog: () => call<LogTail>("read_log"),
  /** Adds a diagnostic note from the interface to the log; never fails loudly. */
  logEvent: (message: string) => call<void>("log_ui_event", { message }).catch(() => undefined),
  /** The Windows service for administrator windows, UAC prompts and the lock screen. */
  serviceState: () => call<ServiceState>("get_service_state"),
  /** Windows asks for administrator rights; resolves when the work is done. */
  setService: (on: boolean) => call<ServiceState>("set_service", { on }),
  /** macOS permissions hosting needs; null where there are none (Windows). */
  hostPermissions: () => call<HostPermissions | null>("get_host_permissions"),
  /** Whether a Wayland desktop shares its screen without asking; null on other systems. */
  screenConsent: () => call<boolean | null>("get_screen_consent"),
  askScreenConsent: () => call<"remembered" | "once" | "declined">("ask_screen_consent"),
  requestHostPermission: (permission: HostPermission) => call<void>("request_host_permission", { permission }),
};
