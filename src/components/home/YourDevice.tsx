import { useTranslation } from "react-i18next";
import { AlertTriangle, Check, Copy } from "lucide-react";
import { toast } from "sonner";
import { StatusDot } from "@/components/common/StatusDot";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Tooltip } from "@/components/ui/tooltip";
import { useAvailability } from "@/hooks/useAvailability";
import { useCopyId } from "@/hooks/useCopyId";
import { MacPermissions } from "@/components/home/MacPermissions";
import { WaylandConsent } from "@/components/home/WaylandConsent";
import { formatRemoteId } from "@/lib/format";
import { cn } from "@/lib/utils";
import { errorMessage } from "@/services/ipc";
import { serverService } from "@/services/server";
import type { DeviceOverview } from "@/types";

/** This computer's ID: the one thing the person being helped has to find and read out. */
export function YourDevice({ overview }: { overview: DeviceOverview }) {
  const { t } = useTranslation();
  const { copy, copied } = useCopyId();
  const availability = useAvailability();
  const groups = formatRemoteId(overview.remoteId).split(" ");
  const tone = availability?.tone ?? "warning";

  return (
    <section aria-labelledby="your-device" className="min-w-0">
      <h2 id="your-device" className="text-[13px] font-semibold text-muted">
        {t("home.yourDevice")}
      </h2>

      <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-3">
        <p
          className="digits flex gap-x-[0.3em] text-[34px] leading-none font-semibold tracking-[-0.01em] whitespace-nowrap"
          aria-label={`${t("home.yourId")}: ${formatRemoteId(overview.remoteId)}`}
          data-selectable
        >
          {groups.map((g, i) => (
            <span key={i}>{g}</span>
          ))}
        </p>
        <Button variant="secondary" size="sm" onClick={() => void copy()} aria-live="polite" className="min-w-[104px]">
          {copied ? <Check className="text-signal" /> : <Copy />}
          {copied ? t("home.copied") : t("home.copyId")}
        </Button>
      </div>

      {availability && (
        <Tooltip content={availability.hint}>
          <p className="mt-4 flex w-fit items-center gap-2 text-[13px] font-medium" role="status" tabIndex={0}>
            <StatusDot tone={tone} />
            <span className={cn(tone === "danger" && "text-danger")}>{availability.status}</span>
          </p>
        </Tooltip>
      )}
      <p className="mt-1.5 max-w-[42ch] text-[13px] leading-relaxed text-muted">
        {t(!overview.canHost ? "home.idHelpViewerOnly" : overview.remoteIdSource === "server" ? "home.idHelp" : "home.idHelpLocal")}
      </p>
      {overview.canHost && <MacPermissions />}
      {overview.canHost && <WaylandConsent />}
      {overview.lan.duplicateIdAt.length > 0 && <DuplicateIdWarning at={overview.lan.duplicateIdAt} />}
    </section>
  );
}

/** Another computer on the LAN uses this ID: connections by ID could reach either one. */
function DuplicateIdWarning({ at }: { at: string[] }) {
  const { t } = useTranslation();
  const requestNewId = async () => {
    try {
      await serverService.requestNewId();
      toast.success(t("home.duplicate.requested"));
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };
  return (
    <div role="alert" className="mt-4 max-w-[52ch] rounded-md border border-warning/40 bg-warning-soft px-3.5 py-3 text-[13px] leading-relaxed">
      <p className="flex items-center gap-2 font-semibold text-warning">
        <AlertTriangle className="size-4 shrink-0" aria-hidden />
        {t("home.duplicate.title")}
      </p>
      <p className="mt-1 text-foreground/85">
        {t("home.duplicate.body", { at: at.join(", ") })}
      </p>
      <ConfirmDialog
        trigger={
          <Button variant="secondary" size="sm" className="mt-2.5">
            {t("home.duplicate.newId")}
          </Button>
        }
        title={t("home.duplicate.confirmTitle")}
        description={t("home.duplicate.confirmBody")}
        confirmLabel={t("home.duplicate.newId")}
        cancelLabel={t("history.cancel")}
        onConfirm={() => void requestNewId()}
      />
    </div>
  );
}
