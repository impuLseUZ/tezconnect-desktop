import { useState } from "react";
import { useTranslation } from "react-i18next";
import { formatRemoteId } from "@/lib/format";
import { sessionService } from "@/services/session";
import { isLive, useSessionStore } from "@/stores/session";

/**
 * Content of the small bar on top of every window while a session opened by the access
 * password runs (src-tauri/src/app/indicator.rs). It can be dragged out of the way.
 */
export function SessionIndicator() {
  const { t } = useTranslation();
  const snapshot = useSessionStore((s) => s.snapshot);
  const [ending, setEnding] = useState(false);
  if (!isLive(snapshot) || snapshot.role !== "host") return <div className="h-full bg-onair" />;
  const who = snapshot.peer.name ?? formatRemoteId(snapshot.peer.remoteId);
  return (
    <div
      role="status"
      data-tauri-drag-region
      className="flex h-full cursor-move items-center gap-2.5 bg-onair pr-2 pl-4 text-[13px] text-onair-foreground select-none"
    >
      <span
        className="pointer-events-none size-2 shrink-0 rounded-full bg-live shadow-[0_0_0_3px_color-mix(in_oklab,var(--live)_30%,transparent)]"
        aria-hidden
      />
      <p className="pointer-events-none min-w-0 flex-1 truncate font-medium">
        {t(snapshot.controlAllowed ? "session.host.indicatorControl" : "session.host.sharing", { who })}
      </p>
      <button
        type="button"
        disabled={ending}
        onClick={() => {
          setEnding(true);
          void sessionService.end(snapshot.id).catch(() => setEnding(false));
        }}
        className="h-7 shrink-0 cursor-default rounded-md bg-white/12 px-3 text-[12.5px] font-semibold text-white transition-colors hover:bg-live focus-visible:outline-white disabled:opacity-60"
      >
        {t("session.host.end")}
      </button>
    </div>
  );
}
