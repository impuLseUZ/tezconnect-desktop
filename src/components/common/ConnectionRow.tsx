import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDownLeft, ArrowUpRight } from "lucide-react";
import { OutcomeBadge } from "@/components/common/OutcomeBadge";
import { formatDate, formatDuration, formatRemoteId, formatTime, relativeDay } from "@/lib/format";
import type { HistoryEntry } from "@/types";

/** Grid template shared by the header and rows of a connection list. */
export const CONNECTION_COLUMNS =
  "grid grid-cols-[20px_minmax(0,1fr)_auto_32px] @2xl:grid-cols-[20px_minmax(0,1.6fr)_minmax(0,1fr)_minmax(0,0.7fr)_minmax(0,0.9fr)_32px] items-center gap-x-4";

export function lastedMs(e: HistoryEntry): number | null {
  return e.outcome === "completed" || e.outcome === "interrupted" ? e.endedAtMs - e.startedAtMs : null;
}

/** "Today, 14:05" / "3 December 2026, 14:05". */
export function useWhen() {
  const { t } = useTranslation();
  return (ms: number, withDay = true) => {
    if (!withDay) return formatTime(ms);
    const day = relativeDay(ms);
    return `${day ? t(`time.${day}`) : formatDate(ms, undefined, true)}, ${formatTime(ms)}`;
  };
}

/**
 * One past session: direction, the other computer (name over ID), when, how long, and how it
 * ended. Below the wide breakpoint the time and duration fold under the name.
 */
export function ConnectionRow({ entry, withDay = true, action }: { entry: HistoryEntry; withDay?: boolean; action?: ReactNode }) {
  const { t } = useTranslation();
  const when = useWhen();
  const lasted = lastedMs(entry);
  const direction = t(`history.direction.${entry.direction}`);
  return (
    <li className={`group ${CONNECTION_COLUMNS} border-b border-border py-2.5 last:border-b-0`}>
      <span className="text-subtle [&_svg]:size-4" title={direction} aria-label={direction} role="img">
        {entry.direction === "outgoing" ? <ArrowUpRight /> : <ArrowDownLeft />}
      </span>
      <div className="min-w-0">
        <p className="truncate text-[13.5px] font-medium">{entry.remoteName ?? t("history.unknownName")}</p>
        <p className="truncate text-[12.5px] text-muted">
          <span className="digits" data-selectable>
            {formatRemoteId(entry.remoteId)}
          </span>
          <span className="@2xl:hidden">
            {" · "}
            {when(entry.startedAtMs, withDay)}
            {lasted != null && ` · ${formatDuration(lasted)}`}
          </span>
        </p>
      </div>
      <span className="hidden truncate text-[13px] whitespace-nowrap text-muted tabular @2xl:block">{when(entry.startedAtMs, withDay)}</span>
      <span className="hidden text-[13px] whitespace-nowrap text-muted tabular @2xl:block">{lasted != null ? formatDuration(lasted) : "—"}</span>
      <span title={entry.error ?? undefined} className="min-w-0">
        <OutcomeBadge outcome={entry.outcome} />
      </span>
      <span className="flex justify-end">{action}</span>
    </li>
  );
}

/** Column captions for wide layouts; hidden when rows fold. */
export function ConnectionHeader({ whenLabel }: { whenLabel: string }) {
  const { t } = useTranslation();
  return (
    <div className={`${CONNECTION_COLUMNS} hidden border-b border-border pb-2 text-[12px] font-medium text-subtle @2xl:grid`} aria-hidden>
      <span />
      <span>{t("history.col.device")}</span>
      <span>{whenLabel}</span>
      <span>{t("history.col.duration")}</span>
      <span>{t("history.col.result")}</span>
      <span />
    </div>
  );
}
