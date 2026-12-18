import { create } from "zustand";
import { deviceService } from "@/services/device";
import { serverService } from "@/services/server";
import type { DeviceOverview, NetworkStatus, ServerStatus } from "@/types";

interface DeviceState {
  overview: DeviceOverview | null;
  server: ServerStatus | null;
  error: string | null;
  load: () => Promise<void>;
  setNetwork: (network: NetworkStatus) => void;
  setServer: (server: ServerStatus) => void;
}

export const useDeviceStore = create<DeviceState>((set, get) => ({
  overview: null,
  server: null,
  error: null,
  load: async () => {
    try {
      const [overview, server] = await Promise.all([deviceService.overview(), serverService.status()]);
      set({ overview, server, error: null });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
    }
  },
  setNetwork: (network) => {
    const overview = get().overview;
    if (overview) set({ overview: { ...overview, network } });
  },
  setServer: (server) => set({ server }),
}));
