import { useTranslation } from "react-i18next";
import type { DotTone } from "@/components/common/StatusDot";
import { useDeviceStore } from "@/stores/device";
import { useSettingsStore } from "@/stores/settings";
import type { ServerProblem } from "@/types";

export interface Availability {
  tone: DotTone;
  /** One or two words for the sidebar. */
  label: string;
  /** A sentence for Home: can requests reach this computer right now? */
  status: string;
  /** Why, and what to do. */
  hint: string;
}

/** Problems the app does not recover from by itself; the user has to act. */
const STOPPING: ServerProblem[] = [
  "blocked",
  "deleted",
  "superseded",
  "enrollmentKey",
  "storage",
  "invalidAddress",
  "clientOutdated",
];

/**
 * Whether other computers can reach this one, combining the network, the Tez Connect
 * server (by ID over the internet) and the LAN listener (by ID or IP on this network).
 */
export function useAvailability(): Availability | null {
  const { t } = useTranslation();
  const overview = useDeviceStore((s) => s.overview);
  const server = useDeviceStore((s) => s.server);
  const allowIncoming = useSettingsStore((s) => s.settings?.allowIncoming ?? true);
  if (!overview) return null;

  const { network, lan } = overview;
  const lanReady = lan.port != null;

  if (!network.online) {
    return { tone: "offline", label: t("status.offline"), status: t("home.statusOffline"), hint: t("status.offlineHint") };
  }
  if (!overview.canHost) {
    // Connecting out works; nobody can connect in, so "ready for requests" would be wrong.
    const online = server?.state === "online";
    return {
      tone: online ? "online" : "warning",
      label: online ? t("status.online") : t("status.connecting"),
      status: t("home.statusViewerOnly"),
      hint: t("status.viewerOnlyHint"),
    };
  }
  if (!allowIncoming) {
    return { tone: "warning", label: t("status.incomingOff"), status: t("home.statusIncomingOff"), hint: t("status.incomingOffHint") };
  }
  if (server?.state === "online") {
    return { tone: "online", label: t("status.online"), status: t("home.statusReady"), hint: t("status.serverOnlineHint") };
  }
  if (!server || server.state === "connecting") {
    return { tone: "warning", label: t("status.connecting"), status: t("home.statusConnecting"), hint: t("status.connectingHint") };
  }

  const problem = server.problem ? t(`server.problem.${server.problem}`) : t("server.problem.network");
  const stopped = server.state === "stopped" && server.problem !== null && STOPPING.includes(server.problem);
  if (lanReady) {
    return {
      tone: stopped ? "danger" : "warning",
      label: t("status.lanOnly"),
      status: t("home.statusLanOnly"),
      hint: problem,
    };
  }
  return { tone: "danger", label: t("status.unavailable"), status: t("home.statusUnavailable"), hint: problem };
}
