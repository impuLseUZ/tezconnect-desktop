import { useCallback, useState } from "react";
import { useNavigate } from "react-router";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import { isLive, useSessionStore } from "@/stores/session";

/** Starts an outgoing session and opens the connection screen; reports why it couldn't start. */
export function useDial() {
  const navigate = useNavigate();
  const busy = useSessionStore((s) => isLive(s.snapshot));
  const [starting, setStarting] = useState(false);

  const dial = useCallback(
    async (target: string): Promise<string | null> => {
      if (busy || starting) return null;
      setStarting(true);
      try {
        const snapshot = await sessionService.connect(target);
        useSessionStore.getState().apply(snapshot);
        navigate("/session");
        return null;
      } catch (e) {
        return errorMessage(e);
      } finally {
        setStarting(false);
      }
    },
    [busy, starting, navigate],
  );

  return { dial, starting, busy };
}
