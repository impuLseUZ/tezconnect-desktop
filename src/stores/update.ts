import { create } from "zustand";
import { updateService } from "@/services/update";
import type { UpdateStatus } from "@/types";

interface UpdateState {
  /** Null until loaded; `checkedAtMs` stays null while the website has no manifest. */
  status: UpdateStatus | null;
  load: () => Promise<void>;
  set: (status: UpdateStatus) => void;
}

export const useUpdateStore = create<UpdateState>((set) => ({
  status: null,
  load: async () => {
    try {
      set({ status: await updateService.status() });
    } catch {
      // Update notices are optional.
    }
  },
  set: (status) => set({ status }),
}));
