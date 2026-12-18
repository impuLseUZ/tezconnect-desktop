import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call } from "./ipc";
import type { DeviceOverview, NetworkStatus } from "@/types";

export const deviceService = {
  overview: () => call<DeviceOverview>("get_device_overview"),
  /** Validates a typed Remote ID in Rust; resolves to the 9 digits. */
  validateRemoteId: (input: string) => call<string>("validate_remote_id", { input }),
  onNetworkStatus: (handler: (status: NetworkStatus) => void): Promise<UnlistenFn> =>
    listen<NetworkStatus>("network://status", (e) => handler(e.payload)),
  /** The Remote ID changed (the server assigned the permanent one). */
  onChanged: (handler: () => void): Promise<UnlistenFn> => listen("device://changed", () => handler()),
};
