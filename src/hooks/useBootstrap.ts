import { useCallback, useEffect, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { deviceService } from "@/services/device";
import { filesService } from "@/services/files";
import { serverService } from "@/services/server";
import { sessionService } from "@/services/session";
import { useDeviceStore } from "@/stores/device";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import { updateService } from "@/services/update";
import { useUpdateStore } from "@/stores/update";

type Phase = "loading" | "ready" | "error";

/** Loads device identity, settings and the current session, and subscribes to live updates. */
export function useBootstrap() {
  const [phase, setPhase] = useState<Phase>("loading");
  const [error, setError] = useState<string | null>(null);

  const run = useCallback(async () => {
    setPhase("loading");
    await Promise.all([
      useDeviceStore.getState().load(),
      useSettingsStore.getState().load(),
      useSessionStore.getState().load(),
      useUpdateStore.getState().load(),
    ]);
    const failure = useDeviceStore.getState().error ?? useSettingsStore.getState().error;
    setError(failure);
    setPhase(failure ? "error" : "ready");
  }, []);

  useEffect(() => {
    void run();
    const unlisteners: UnlistenFn[] = [];
    let disposed = false;
    const keep = (p: Promise<UnlistenFn>) =>
      p
        .then((fn) => {
          if (disposed) fn();
          else unlisteners.push(fn);
        })
        .catch(() => undefined);

    keep(deviceService.onNetworkStatus((status) => useDeviceStore.getState().setNetwork(status)));
    keep(deviceService.onChanged(() => void useDeviceStore.getState().load()));
    keep(serverService.onStatus((status) => useDeviceStore.getState().setServer(status)));
    keep(sessionService.onChanged((snapshot) => useSessionStore.getState().apply(snapshot)));
    keep(sessionService.onHostStats((stats) => useSessionStore.getState().setHostStats(stats)));
    keep(filesService.onTransfers((update) => useSessionStore.getState().setHostTransfers(update)));
    keep(updateService.onStatus((status) => useUpdateStore.getState().set(status)));
    // The LAN listener starts in the background; refresh its status once it is up.
    const lanRefresh = setTimeout(() => void useDeviceStore.getState().load(), 2500);

    return () => {
      disposed = true;
      clearTimeout(lanRefresh);
      unlisteners.forEach((fn) => fn());
    };
  }, [run]);

  return { phase, error, retry: run };
}
