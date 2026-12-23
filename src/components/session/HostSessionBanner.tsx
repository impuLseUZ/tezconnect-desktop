import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Eye, MousePointer2, Paperclip } from "lucide-react";
import { toast } from "sonner";
import { MonitorPicker } from "@/components/session/MonitorPicker";
import { TransfersPanel } from "@/components/session/TransfersPanel";
import { useNow } from "@/hooks/useNow";
import { usePeerVersionNotice } from "@/hooks/usePeerVersionNotice";
import { formatBitrate, formatClock, formatRemoteId } from "@/lib/format";
import { filesService } from "@/services/files";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import { useSessionStore } from "@/stores/session";

/**
 * "On air" bar above the whole window while this screen is shared: who is watching, for how
 * long, and a way to stop at any moment. Graphite with a red dot — unmistakable, not alarming.
 */
export function HostSessionBanner() {
  const { t } = useTranslation();
  const snapshot = useSessionStore((s) => s.snapshot);
  const stats = useSessionStore((s) => s.hostStats);
  const transfers = useSessionStore((s) => s.hostTransfers);
  const [showFiles, setShowFiles] = useState(false);
  const live = snapshot?.role === "host" && (snapshot.phase === "negotiating" || snapshot.phase === "active") ? snapshot : null;
  const now = useNow(1000, !!live);
  const [ending, setEnding] = useState(false);
  const [switching, setSwitching] = useState(false);
  usePeerVersionNotice(live?.phase === "active" ? live.id : null, live?.connectedAtMs ?? null, live?.peerAppVersion ?? null);
  if (!live) return null;

  const active = live.phase === "active";
  const who = live.peer.name ?? formatRemoteId(live.peer.remoteId);
  const end = async () => {
    setEnding(true);
    try {
      await sessionService.end(live.id);
    } catch (e) {
      toast.error(errorMessage(e));
      setEnding(false);
    }
  };
  const control = live.controlAllowed;
  const toggleControl = async () => {
    setSwitching(true);
    try {
      await sessionService.setControl(live.id, !control);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setSwitching(false);
    }
  };
  const ControlIcon = control ? MousePointer2 : Eye;
  const canSendFiles = active && control && live.filesAvailable;
  const sending = transfers.some((x) => x.state === "active" || x.state === "queued");
  const pickFiles = async () => {
    try {
      await filesService.pickAndSend(live.id);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };
  const reveal = async (path: string) => {
    try {
      await filesService.reveal(path);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  return (
    <div className="relative z-30 shrink-0">
      <div role="status" className="flex h-10 items-center gap-3 bg-onair pr-2 pl-4 text-[13px] text-onair-foreground">
        <span className="size-2 shrink-0 rounded-full bg-live shadow-[0_0_0_3px_color-mix(in_oklab,var(--live)_30%,transparent)]" aria-hidden />
        <ControlIcon className="size-4 shrink-0 text-onair-foreground/60" aria-label={t(control ? "session.host.controlOnHint" : "session.host.controlOffHint")} />
        <p className="min-w-0 flex-1 truncate">
          <span className="font-medium">{active ? t("session.host.sharing", { who }) : t("session.host.connecting", { who })}</span>
          {live.peer.remoteId && live.peer.name && (
            <span className="digits ml-2 text-onair-foreground/60">{formatRemoteId(live.peer.remoteId)}</span>
          )}
          {live.byPassword && <span className="ml-2 text-onair-foreground/60">{t("session.host.byPassword")}</span>}
        </p>
        {live.verificationCode && (
          <span
            className="hidden shrink-0 items-baseline gap-1.5 text-[12.5px] text-onair-foreground/60 md:inline-flex"
            title={t("session.verify.hint")}
          >
            {t("session.verify.label")}
            <span className="digits text-[13px] font-semibold tracking-[0.04em] text-white">{live.verificationCode}</span>
          </span>
        )}
        {active && stats && (
          <span className="hidden text-[12.5px] whitespace-nowrap text-onair-foreground/60 tabular lg:inline" title={stats.path ?? undefined}>
            {stats.fps.toFixed(0)} fps · {formatBitrate(stats.bitrateKbps)}
            {stats.rttMs != null && ` · ${stats.rttMs.toFixed(0)} ms`}
          </span>
        )}
        {active && live.connectedAtMs && (
          <span className="text-[13px] font-medium tabular" title={t("session.host.duration")}>
            {formatClock(now - live.connectedAtMs)}
          </span>
        )}
        {active && (
          <MonitorPicker
            monitors={live.monitors}
            current={live.monitor}
            onChange={(index) =>
              void sessionService.shareMonitor(live.id, index).catch((e: unknown) => toast.error(errorMessage(e)))
            }
          />
        )}
        {(canSendFiles || transfers.length > 0) && (
          <button
            type="button"
            aria-pressed={showFiles}
            onClick={() => setShowFiles((v) => !v)}
            className="relative inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-[12.5px] font-medium text-onair-foreground/80 transition-colors hover:bg-white/10 hover:text-white focus-visible:outline-white aria-pressed:bg-white/12 aria-pressed:text-white [&_svg]:size-3.5"
          >
            <Paperclip aria-hidden />
            {t("session.files.title")}
            {sending && <span className="size-1.5 rounded-full bg-accent" aria-hidden />}
          </button>
        )}
        <button
          type="button"
          disabled={switching || ending}
          onClick={() => void toggleControl()}
          title={t(control ? "session.host.controlOnHint" : "session.host.controlOffHint")}
          className="h-7 shrink-0 rounded-md px-3 text-[12.5px] font-medium text-onair-foreground/80 transition-colors hover:bg-white/10 hover:text-white focus-visible:outline-white disabled:opacity-60"
        >
          {t(control ? "session.host.denyControl" : "session.host.allowControl")}
        </button>
        <button
          type="button"
          disabled={ending}
          onClick={() => void end()}
          className="h-7 shrink-0 rounded-md bg-white/12 px-3 text-[12.5px] font-semibold text-white transition-colors hover:bg-live focus-visible:outline-white disabled:opacity-60"
        >
          {t("session.host.end")}
        </button>
      </div>
      {showFiles && (
        <TransfersPanel
          className="absolute top-full right-2 mt-1.5"
          transfers={transfers}
          canSend={canSendFiles}
          onSend={() => void pickFiles()}
          onCancel={(key) => void filesService.cancel(live.id, key).catch((e: unknown) => toast.error(errorMessage(e)))}
          onReveal={(path) => void reveal(path)}
          onClose={() => setShowFiles(false)}
        />
      )}
    </div>
  );
}
