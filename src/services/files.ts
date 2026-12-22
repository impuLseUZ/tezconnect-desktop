import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { AppError, call } from "@/services/ipc";
import type { TransfersUpdate } from "@/types";

/** Files between the two computers (src-tauri/src/files, src-tauri/src/commands/files.rs). */
export const filesService = {
  /** Host: shows a file picker and sends the picked files; resolves with how many. */
  pickAndSend: (sessionId: string) => call<number>("pick_files_to_send", { sessionId }),
  /** Host: stops one file. */
  cancel: (sessionId: string, key: string) => call<void>("cancel_file_transfer", { sessionId, key }),
  /** Host: its list of files whenever it changes. */
  onTransfers: (handler: (update: TransfersUpdate) => void): Promise<UnlistenFn> =>
    listen<TransfersUpdate>("files://transfers", (e) => handler(e.payload)),

  /** Viewer: a file from the host starts; returns its id for the calls below. */
  receiveStart: (name: string, size: number) => call<number>("receive_file_start", { name, size }),
  /** Viewer: bytes of that file, in order. */
  receiveWrite: async (id: number, bytes: Uint8Array): Promise<void> => {
    try {
      await invoke("receive_file_write", bytes, { headers: { "x-file": String(id) } });
    } catch (raw) {
      const e = raw as { code?: unknown; message?: unknown };
      throw new AppError(String(e?.code ?? "unknown"), String(e?.message ?? raw));
    }
  },
  /** Viewer: all bytes arrived; returns where the file was saved. */
  receiveFinish: (id: number) => call<string>("receive_file_finish", { id }),
  /** Viewer: the file was stopped; what arrived of it is deleted. */
  receiveAbort: (id: number) => call<void>("receive_file_abort", { id }),

  /** Shows a received file in Explorer or Finder. */
  reveal: (path: string) => call<void>("reveal_received_file", { path }),
};
