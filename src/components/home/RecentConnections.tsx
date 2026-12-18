import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { MonitorSmartphone, RotateCw } from "lucide-react";
import { ConnectionHeader, ConnectionRow } from "@/components/common/ConnectionRow";
import { EmptyState } from "@/components/common/EmptyState";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { formatRemoteId } from "@/lib/format";
import { cn } from "@/lib/utils";
import { historyService } from "@/services/history";
import type { HistoryEntry } from "@/types";

const RECENT_LIMIT = 5;

/** The last few sessions, with a quick way to connect again to a computer you reached before. */
export function RecentConnections({ onRedial, disabled }: { onRedial: (remoteId: string) => void; disabled: boolean }) {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<HistoryEntry[] | null>(null);

  useEffect(() => {
    historyService
      .list()
      .then((list) => setEntries(list.slice(0, RECENT_LIMIT)))
      .catch(() => setEntries([]));
  }, []);

  return (
    <section aria-labelledby="recent-title">
      <div className="flex items-baseline justify-between pb-3">
        <h2 id="recent-title" className="text-[15px] font-semibold">
          {t("home.recent")}
        </h2>
        {entries && entries.length > 0 && (
          <Link to="/history" className="text-[13px] font-medium text-accent-text hover:underline">
            {t("home.allHistory")}
          </Link>
        )}
      </div>

      {entries === null ? (
        <div className="space-y-2">
          <Skeleton className="h-11" />
          <Skeleton className="h-11" />
        </div>
      ) : entries.length === 0 ? (
        <EmptyState
          className="rounded-lg border border-dashed border-border-strong/70 py-9"
          icon={<MonitorSmartphone />}
          title={t("home.recentEmptyTitle")}
          hint={t("home.recentEmpty")}
        />
      ) : (
        <>
          <ConnectionHeader whenLabel={t("history.col.when")} />
          <ul>
            {entries.map((e) => (
              <ConnectionRow
                key={e.id}
                entry={e}
                action={
                  <Button
                      variant="ghost"
                      size="icon"
                      aria-label={t("home.redial", { id: formatRemoteId(e.remoteId) })}
                      title={t("home.redial", { id: formatRemoteId(e.remoteId) })}
                      onClick={() => onRedial(e.remoteId)}
                      disabled={disabled}
                      className={cn("opacity-0 group-hover:opacity-100 focus-visible:opacity-100", disabled && "invisible")}
                    >
                      <RotateCw />
                    </Button>
                }
              />
            ))}
          </ul>
        </>
      )}
    </section>
  );
}
