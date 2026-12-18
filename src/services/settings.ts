import { call } from "./ipc";
import type { Settings } from "@/types";

export const settingsService = {
  get: () => call<Settings>("get_settings"),
  update: (settings: Settings) => call<Settings>("update_settings", { settings }),
};
