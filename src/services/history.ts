import { call } from "./ipc";
import type { HistoryEntry } from "@/types";

export const historyService = {
  list: () => call<HistoryEntry[]>("list_history"),
  remove: (id: string) => call<void>("delete_history_entry", { id }),
  clear: () => call<void>("clear_history"),
};
