import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowDownToLine, Loader2, RefreshCw, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tooltip } from "@/components/ui/tooltip";
import { errorMessage } from "@/services/ipc";
import { updateService } from "@/services/update";
import { useUpdateStore } from "@/stores/update";
import type { UpdateStatus } from "@/types";

/**
 * Update notices, all driven by the website's latest.json. While the website publishes
 * no manifest, none of them shows anything.
 */

function useDownload() {
  const { t } = useTranslation();
  return () => updateService.openDownload().catch(() => toast.error(t("update.openFailed")));
}

/**
 * The one action for a newer version: this copy installs it itself when it can, otherwise
 * (portable, Mac, or after a failure) the download page opens.
 */
function useUpdateAction(status: UpdateStatus | null) {
  const { t } = useTranslation();
  const download = useDownload();
  const install = status?.install ?? { state: "idle" as const };
  const busy = install.state === "downloading" || install.state === "installing";
  const self = Boolean(status?.installable) && install.state !== "failed";
  const label = !self
    ? t("update.download")
    : install.state === "downloading"
      ? t("update.downloading", { percent: install.percent })
      : install.state === "installing"
        ? t("update.installing")
        : t("update.install");
  const run = () => {
    if (!self) void download();
    else if (!busy) void updateService.install().catch((e: unknown) => toast.error(errorMessage(e)));
  };
  const Icon = busy && self ? Loader2 : self ? RefreshCw : ArrowDownToLine;
  return { run, busy: busy && self, self, label, icon: <Icon className={busy && self ? "animate-spin" : undefined} aria-hidden /> };
}

/** Says once that an update could not be installed; the buttons offer the download then. */
export function UpdateFailureToast() {
  const { t } = useTranslation();
  const failed = useUpdateStore((s) => (s.status?.install.state === "failed" ? s.status.install.message : null));
  const told = useRef<string | null>(null);
  useEffect(() => {
    if (failed && told.current !== failed) toast.error(t("update.installFailed"), { id: "update-failed", duration: 10_000 });
    told.current = failed;
  }, [failed, t]);
  return null;
}

function useNotes(status: UpdateStatus | null): string | undefined {
  const { i18n } = useTranslation();
  if (!status) return undefined;
  return status.notes[i18n.language] ?? status.notes.ru ?? status.notes.en;
}

/** Sidebar, under the version: a quiet link when a newer version exists. */
export function UpdateSidebarNotice() {
  const { t } = useTranslation();
  const status = useUpdateStore((s) => s.status);
  const action = useUpdateAction(status);
  const notes = useNotes(status);
  if (!status?.available || status.required || !status.latest) return null;
  const link = (
    <button
      type="button"
      onClick={action.run}
      disabled={action.busy}
      className="flex w-fit items-center gap-1.5 rounded text-left text-[12.5px] font-medium text-accent-text enabled:hover:underline [&_svg]:size-3.5 [&_svg]:shrink-0"
    >
      {action.icon}
      {action.busy ? action.label : t(action.self ? "update.installVersion" : "update.available", { version: status.latest })}
    </button>
  );
  return notes ? (
    <Tooltip content={notes} side="right">
      {link}
    </Tooltip>
  ) : (
    link
  );
}

/** Above everything when this version is below the minimum the website names. */
export function RequiredUpdateBar() {
  const { t } = useTranslation();
  const status = useUpdateStore((s) => s.status);
  const action = useUpdateAction(status);
  if (!status?.required || !status.latest) return null;
  return (
    <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-warning/30 bg-warning-soft py-2 pr-2 pl-4 text-[13px]">
      <TriangleAlert className="size-4 shrink-0 text-warning" aria-hidden />
      <p className="min-w-0 flex-1">
        <span className="font-semibold">{t("update.requiredTitle")}</span>
        <span className="ml-2 text-foreground/80">{t("update.requiredBody", { version: status.latest })}</span>
      </p>
      <Button size="sm" disabled={action.busy} onClick={action.run}>
        {action.icon}
        {action.busy ? action.label : t(action.self ? "update.installVersion" : "update.downloadVersion", { version: status.latest })}
      </Button>
    </div>
  );
}

/**
 * Settings → About: the state of updates, once the website has been read. With automatic
 * checks off it shows even before the first check, so the person can still press "Check".
 */
export function UpdateSettingsStatus({ manualOnly = false }: { manualOnly?: boolean }) {
  const { t } = useTranslation();
  const status = useUpdateStore((s) => s.status);
  const action = useUpdateAction(status);
  const notes = useNotes(status);
  const [checking, setChecking] = useState(false);
  const known = Boolean(status?.checkedAtMs && status.latest);
  if (!known && !manualOnly) return null;

  const check = async () => {
    setChecking(true);
    try {
      await updateService.check();
    } finally {
      // The answer comes as an event; give it a moment before allowing another click.
      setTimeout(() => setChecking(false), 3000);
    }
  };

  return (
    <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 border-t border-border py-4">
      <div className="min-w-0 flex-1">
        <p className="text-[13.5px] font-medium">{t("update.title")}</p>
        <p className="mt-1 text-[12.5px] leading-relaxed text-muted">
          {!status || !known
            ? t("update.notChecked")
            : status.available
              ? t("update.newer", { latest: status.latest, current: status.current })
              : t("update.upToDate", { version: status.current })}
        </p>
        {status?.available && status.installable && status.install.state === "failed" && (
          <p className="mt-1 text-[12.5px] leading-relaxed text-warning">{t("update.installFailed")}</p>
        )}
        {status?.available && notes && <p className="mt-1 text-[12.5px] leading-relaxed whitespace-pre-line text-muted">{notes}</p>}
      </div>
      <div className="flex gap-2">
        {status?.available && (
          <Button size="sm" disabled={action.busy} onClick={action.run}>
            {action.icon}
            {action.label}
          </Button>
        )}
        <Button variant="secondary" size="sm" disabled={checking} onClick={() => void check()}>
          {checking ? t("update.checking") : t("update.check")}
        </Button>
      </div>
    </div>
  );
}
