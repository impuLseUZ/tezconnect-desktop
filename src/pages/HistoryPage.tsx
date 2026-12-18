import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { History, Search, SearchX, Trash2, X } from "lucide-react";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { ConnectionHeader, ConnectionRow } from "@/components/common/ConnectionRow";
import { EmptyState } from "@/components/common/EmptyState";
import { Page, PageHeader } from "@/components/common/PageHeader";
import { dayKey, formatDate, relativeDay } from "@/lib/format";
import { errorMessage } from "@/services/ipc";
import { historyService } from "@/services/history";
import type { HistoryEntry, SessionDirection, SessionOutcome } from "@/types";

type DirectionFilter = "all" | SessionDirection;
type OutcomeFilter = "all" | SessionOutcome;
const OUTCOMES: SessionOutcome[] = ["completed", "interrupted", "rejected", "failed", "cancelled"];

/** Every session on this computer: searchable by name or ID, filterable, grouped by day. */
export function HistoryPage() {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<HistoryEntry[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [direction, setDirection] = useState<DirectionFilter>("all");
  const [outcome, setOutcome] = useState<OutcomeFilter>("all");

  const load = useCallback(async () => {
    try {
      setEntries(await historyService.list());
      setLoadError(null);
    } catch (e) {
      setLoadError(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const qDigits = q.replace(/\s/g, "");
    return (entries ?? []).filter((e) => {
      if (direction !== "all" && e.direction !== direction) return false;
      if (outcome !== "all" && e.outcome !== outcome) return false;
      if (!q) return true;
      return (e.remoteName ?? "").toLowerCase().includes(q) || (/^\d+$/.test(qDigits) && e.remoteId.includes(qDigits));
    });
  }, [entries, query, direction, outcome]);

  const days = useMemo(() => {
    const groups: { key: string; first: number; items: HistoryEntry[] }[] = [];
    for (const e of filtered) {
      const key = dayKey(e.startedAtMs);
      const last = groups[groups.length - 1];
      if (last && last.key === key) last.items.push(e);
      else groups.push({ key, first: e.startedAtMs, items: [e] });
    }
    return groups;
  }, [filtered]);

  const remove = async (id: string) => {
    try {
      await historyService.remove(id);
      setEntries((list) => list?.filter((e) => e.id !== id) ?? null);
      toast.success(t("history.deleted"));
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const clear = async () => {
    try {
      await historyService.clear();
      setEntries([]);
      toast.success(t("history.cleared"));
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const resetFilters = () => {
    setQuery("");
    setDirection("all");
    setOutcome("all");
  };

  const count = entries?.length ?? 0;
  const filtering = query.trim() !== "" || direction !== "all" || outcome !== "all";
  const dayTitle = (ms: number) => {
    const rel = relativeDay(ms);
    return rel ? t(`time.${rel}`) : formatDate(ms);
  };

  return (
    <Page wide>
      <PageHeader
        title={t("history.title")}
        subtitle={t("history.subtitle")}
        actions={
          count > 0 && (
            <ConfirmDialog
              trigger={
                <Button variant="ghost" size="sm">
                  <Trash2 />
                  {t("history.clear")}
                </Button>
              }
              title={t("history.clearTitle")}
              description={t("history.clearBody", { count })}
              confirmLabel={t("history.clearConfirm")}
              cancelLabel={t("history.cancel")}
              onConfirm={() => void clear()}
            />
          )
        }
      />

      {loadError ? (
        <div className="flex items-center gap-4 border-t border-border py-8" role="alert">
          <p className="text-[13.5px] text-danger">{loadError}</p>
          <Button variant="secondary" size="sm" onClick={() => void load()}>
            {t("app.retry")}
          </Button>
        </div>
      ) : entries === null ? (
        <div className="space-y-2 pt-2">
          <Skeleton className="h-9 w-72" />
          <Skeleton className="h-12" />
          <Skeleton className="h-12" />
          <Skeleton className="h-12" />
        </div>
      ) : entries.length === 0 ? (
        <EmptyState
          className="rounded-lg border border-dashed border-border-strong/70"
          icon={<History />}
          title={t("history.empty")}
          hint={t("history.emptyHint")}
        />
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2 pb-5">
            <div className="relative min-w-[220px] flex-1 @3xl:max-w-[320px]">
              <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-subtle" aria-hidden />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("history.search")}
                aria-label={t("history.search")}
                className="h-9 w-full rounded-md border border-border-strong/80 bg-surface pr-8 pl-9 text-[13.5px] placeholder:text-subtle hover:border-border-strong focus-visible:border-accent focus-visible:ring-3 focus-visible:ring-accent/18 focus-visible:outline-none [&::-webkit-search-cancel-button]:hidden"
              />
              {query && (
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  aria-label={t("history.clearSearch")}
                  className="absolute top-1/2 right-1.5 grid size-6 -translate-y-1/2 place-items-center rounded text-subtle hover:bg-surface-3 hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              )}
            </div>
            <Segmented
              ariaLabel={t("history.filter.direction")}
              value={direction}
              onChange={setDirection}
              options={[
                { value: "all", label: t("history.filter.all") },
                { value: "outgoing", label: t("history.direction.outgoing") },
                { value: "incoming", label: t("history.direction.incoming") },
              ]}
            />
            <Select
              ariaLabel={t("history.filter.result")}
              value={outcome}
              onChange={setOutcome}
              className="min-w-40"
              options={[
                { value: "all", label: t("history.filter.anyResult") },
                ...OUTCOMES.map((o) => ({ value: o, label: t(`history.outcome.${o}`) })),
              ]}
            />
            {filtering && (
              <p className="ml-auto text-[12.5px] text-muted tabular" aria-live="polite">
                {t("history.shown", { count: filtered.length, total: count })}
              </p>
            )}
          </div>

          {filtered.length === 0 ? (
            <EmptyState
              icon={<SearchX />}
              title={t("history.noMatches")}
              hint={t("history.noMatchesHint")}
              action={
                <Button variant="secondary" size="sm" onClick={resetFilters}>
                  {t("history.resetFilters")}
                </Button>
              }
            />
          ) : (
            <>
              <ConnectionHeader whenLabel={t("history.col.time")} />
              <div className="space-y-6 pt-1">
                {days.map((day) => (
                  <section key={day.key} aria-label={dayTitle(day.first)}>
                    <h2 className="sticky top-0 z-[1] -mx-2 bg-surface/95 px-2 pt-3 pb-1.5 text-[12.5px] font-semibold text-muted">
                      {dayTitle(day.first)}
                    </h2>
                    <ul>
                      {day.items.map((e) => (
                        <ConnectionRow
                          key={e.id}
                          entry={e}
                          withDay={false}
                          action={
                            <Button
                              variant="ghost"
                              size="icon"
                              aria-label={t("history.delete")}
                              title={t("history.delete")}
                              className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                              onClick={() => void remove(e.id)}
                            >
                              <X />
                            </Button>
                          }
                        />
                      ))}
                    </ul>
                  </section>
                ))}
              </div>
            </>
          )}
        </>
      )}
    </Page>
  );
}
