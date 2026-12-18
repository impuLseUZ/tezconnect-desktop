import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowDownToLine, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tooltip } from "@/components/ui/tooltip";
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

function useNotes(status: UpdateStatus | null): string | undefined {
  const { i18n } = useTranslation();
  if (!status) return undefined;
  return status.notes[i18n.language] ?? status.notes.ru ?? status.notes.en;
}

/** Sidebar, under the version: a quiet link when a newer version exists. */
export function UpdateSidebarNotice() {
  const { t } = useTranslation();
  const status = useUpdateStore((s) => s.status);
  const download = useDownload();
  const notes = useNotes(status);
  if (!status?.available || status.required || !status.latest) return null;
  const link = (
    <button
      type="button"
      onClick={() => void download()}
      className="flex w-fit items-center gap-1.5 rounded text-[12.5px] font-medium text-accent-text hover:underline"
    >
      <ArrowDownToLine className="size-3.5" aria-hidden />
      {t("update.available", { version: status.latest })}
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
  const download = useDownload();
  if (!status?.required || !status.latest) return null;
  return (
    <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-warning/30 bg-warning-soft py-2 pr-2 pl-4 text-[13px]">
      <TriangleAlert className="size-4 shrink-0 text-warning" aria-hidden />
      <p className="min-w-0 flex-1">
        <span className="font-semibold">{t("update.requiredTitle")}</span>
        <span className="ml-2 text-foreground/80">{t("update.requiredBody", { version: status.latest })}</span>
      </p>
      <Button size="sm" onClick={() => void download()}>
        <ArrowDownToLine />
        {t("update.downloadVersion", { version: status.latest })}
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
  const download = useDownload();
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
        {status?.available && notes && <p className="mt-1 text-[12.5px] leading-relaxed whitespace-pre-line text-muted">{notes}</p>}
      </div>
      <div className="flex gap-2">
        {status?.available && (
          <Button size="sm" onClick={() => void download()}>
            <ArrowDownToLine />
            {t("update.download")}
          </Button>
        )}
        <Button variant="secondary" size="sm" disabled={checking} onClick={() => void check()}>
          {checking ? t("update.checking") : t("update.check")}
        </Button>
      </div>
    </div>
  );
}
