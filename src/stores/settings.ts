import { create } from "zustand";
import { settingsService } from "@/services/settings";
import type { Settings } from "@/types";

interface SettingsState {
  settings: Settings | null;
  error: string | null;
  load: () => Promise<void>;
  /** Applies a partial change, persists it in Rust and stores the normalized result. */
  update: (patch: Partial<Settings>) => Promise<Settings>;
}

export const useSettingsStore = create<SettingsState>((set, get) => ({
  settings: null,
  error: null,
  load: async () => {
    try {
      set({ settings: await settingsService.get(), error: null });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
    }
  },
  update: async (patch) => {
    const current = get().settings;
    if (!current) throw new Error("Settings are not loaded yet");
    const saved = await settingsService.update({ ...current, ...patch });
    set({ settings: saved });
    return saved;
  },
}));
