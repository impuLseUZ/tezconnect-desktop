import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertDialog as AD } from "radix-ui";
import { Eye, KeyRound, MonitorUp, MousePointer2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useNow } from "@/hooks/useNow";
import { formatRemoteId } from "@/lib/format";
import { errorMessage } from "@/services/ipc";
import { sessionService } from "@/services/session";
import { useSessionStore } from "@/stores/session";
import { useSettingsStore } from "@/stores/settings";
import type { SessionSnapshot } from "@/types";

const APPROVAL_MS = 30_000;

/** The host's pending request, if any. */
function usePendingRequest(): SessionSnapshot | null {
  const snapshot = useSessionStore((s) => s.snapshot);
  return snapshot?.role === "host" && snapshot.phase === "awaitingApproval" ? snapshot : null;
}

/**
 * The request inside the main window. Normally the request opens in its own window on
 * top of everything (`ApprovalWindow`); this is the fallback when that window could not
 * be created.
 */
export function IncomingRequestDialog() {
  const pending = usePendingRequest();
  if (!pending || pending.approvalInWindow) return null;
  return (
    <AD.Root open>
      <AD.Portal>
        <AD.Overlay className="fixed inset-0 z-40 bg-[rgb(10_12_16/0.5)]" />
        <RequestBody pending={pending} variant="dialog" />
      </AD.Portal>
    </AD.Root>
  );
}

/** Content of the separate always-on-top request window (route `/approval`). */
export function ApprovalWindow() {
  const pending = usePendingRequest();
  if (!pending) return <div className="h-full bg-surface" />;
  return (
    <AD.Root open>
      <RequestBody pending={pending} variant="window" />
    </AD.Root>
  );
}

/**
 * Shown on the host when someone asks to view this screen. Nothing is captured until the
 * person here presses Allow; Decline is focused so a stray Enter never accepts, and Esc
 * declines. Mouse and keyboard control is a separate choice, preset from Settings.
 */
function RequestBody({ pending, variant }: { pending: SessionSnapshot; variant: "dialog" | "window" }) {
  const { t } = useTranslation();
  const now = useNow(250, true);
  const [answering, setAnswering] = useState(false);
  const controlByDefault = useSettingsStore((s) => s.settings?.allowControl ?? true);
  const shareClipboard = useSettingsStore((s) => s.settings?.shareClipboard ?? true);
  const shareFiles = useSettingsStore((s) => s.settings?.shareFiles ?? true);
  const controlOnKey = shareClipboard
    ? shareFiles
      ? "session.request.controlOnBoth"
      : "session.request.controlOnClipboard"
    : shareFiles
      ? "session.request.controlOnFiles"
      : "session.request.controlOn";
  // The choice belongs to one request; a new request starts from the setting again.
  const [controlChoice, setControlChoice] = useState<{ id: string; allow: boolean } | null>(null);
  const allowControl = controlChoice?.id === pending.id ? controlChoice.allow : controlByDefault;
  const deadline = pending.decisionDeadlineMs ?? pending.createdAtMs + APPROVAL_MS;
  const leftMs = Math.max(0, deadline - now);
  const share = Math.min(1, leftMs / Math.max(1, deadline - pending.createdAtMs));
  const name = pending.peer.name ?? t("session.request.unknownName");

  useEffect(() => {
    if (variant === "window") document.title = t("session.request.title", { name });
  }, [variant, name, t]);

  const respond = async (accept: boolean) => {
    setAnswering(true);
    try {
      await sessionService.respond(pending.id, accept, accept && allowControl);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setAnswering(false);
    }
  };

  return (
    <AD.Content
      className={
        variant === "dialog"
          ? "animate-enter fixed inset-0 z-50 m-auto h-fit w-[min(420px,calc(100vw-32px))] overflow-hidden rounded-lg border border-border bg-surface shadow-pop"
          : "flex h-full w-full flex-col bg-surface outline-none"
      }
      onEscapeKeyDown={(e) => {
        e.preventDefault();
        if (!answering) void respond(false);
      }}
    >
      <div className={variant === "window" ? "flex-1 px-6 pt-5 pb-4" : "px-6 pt-6 pb-5"}>
        <div className="flex items-center justify-between gap-3">
          <span className="flex items-center gap-2 text-[12.5px] font-semibold text-accent-text">
            <MonitorUp className="size-4" aria-hidden />
            {t("session.request.eyebrow")}
          </span>
          <span
            className="text-[12.5px] font-medium text-muted tabular"
            title={t("session.request.countdown", { seconds: Math.ceil(leftMs / 1000) })}
          >
            <span className="sr-only">{t("session.request.countdown", { seconds: Math.ceil(leftMs / 1000) })}</span>
            <span aria-hidden>{t("session.request.left", { seconds: Math.ceil(leftMs / 1000) })}</span>
          </span>
        </div>

        <AD.Title className="mt-3 text-[17px] leading-snug font-semibold">{t("session.request.title", { name })}</AD.Title>
        <p className="mt-1 text-[13px] text-muted" data-selectable>
          {pending.peer.remoteId && <span className="digits font-medium text-foreground">{formatRemoteId(pending.peer.remoteId)}</span>}
          {pending.peer.remoteId && pending.peer.address && " · "}
          {pending.peer.address && <span className="tech">{pending.peer.address}</span>}
        </p>

        <AD.Description asChild>
          <ul className="mt-5 space-y-2 border-t border-border pt-4 text-[13px] leading-snug text-muted">
            <li className="flex gap-2.5">
              <Eye className="mt-px size-4 shrink-0 text-foreground/70" aria-hidden />
              {t("session.request.sees")}
            </li>
            {pending.passwordPossible && (
              <li className="flex gap-2.5">
                <KeyRound className="mt-px size-4 shrink-0 text-foreground/70" aria-hidden />
                {t("session.request.password")}
              </li>
            )}
          </ul>
        </AD.Description>
        <label className="mt-3 flex cursor-pointer gap-2.5 rounded-md border border-border px-3 py-2.5 text-[13px] leading-snug has-[:focus-visible]:border-accent">
          <MousePointer2 className="mt-px size-4 shrink-0 text-foreground/70" aria-hidden />
          <span className="min-w-0 flex-1">
            <span className="block font-medium text-foreground">{t("session.request.allowControl")}</span>
            <span className="mt-0.5 block text-muted" aria-live="polite">
              {allowControl
                ? t(controlOnKey)
                : t("session.request.noControl")}
            </span>
          </span>
          <Switch
            checked={allowControl}
            disabled={answering}
            onCheckedChange={(allow) => setControlChoice({ id: pending.id, allow })}
            className="mt-0.5"
          />
        </label>
      </div>

      <div className="flex items-center justify-end gap-3 border-t border-border bg-surface-2 px-6 py-3.5">
        <div className="flex gap-2">
          <AD.Cancel asChild>
            <Button variant="secondary" autoFocus disabled={answering} onClick={() => void respond(false)}>
              {t("session.request.decline")}
            </Button>
          </AD.Cancel>
          <AD.Action asChild>
            <Button disabled={answering} onClick={() => void respond(true)}>
              {t("session.request.accept")}
            </Button>
          </AD.Action>
        </div>
      </div>
      {/* Time left to decide, draining. */}
      <div className="h-0.5 shrink-0 bg-surface-3" aria-hidden>
        <div className="h-full bg-accent transition-[width] duration-300 ease-linear" style={{ width: `${share * 100}%` }} />
      </div>
    </AD.Content>
  );
}
