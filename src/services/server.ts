import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call } from "./ipc";
import type { ServerStatus } from "@/types";

export const serverService = {
  status: () => call<ServerStatus>("get_server_status"),
  /** Connects to the server again right away. */
  reconnect: () => call<void>("reconnect_server"),
  /** Registers this computer again under a new Remote ID. */
  requestNewId: () => call<void>("request_new_remote_id"),
  onStatus: (handler: (status: ServerStatus) => void): Promise<UnlistenFn> =>
    listen<ServerStatus>("server://status", (e) => handler(e.payload)),
};
