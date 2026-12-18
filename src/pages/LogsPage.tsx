import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowDown, Copy, FolderOpen, ScrollText, Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { Skeleton } from "@/components/ui/skeleton";
import { EmptyState } from "@/components/common/EmptyState";
import { Page, PageHeader } from "@/components/common/PageHeader";
import { isImportant, matchesQuery, parseLogLine, type LogLevel, type LogLine } from "@/lib/logLines";
import { cn } from "@/lib/utils";
import { appService } from "@/services/app";
import { errorMessage } from "@/services/ipc";
import type { LogTail } from "@/types";

/** The log is re-read this often while the page is open. */
const REFRESH_MS = 2000;
/** How close to the bottom still counts as "following" new lines. */
const FOLLOW_SLACK_PX = 48;

type LevelFilter = "all" | "important";

const LEVEL_TONE: Record<LogLevel, string> = {
  TRACE: "text-subtle",
  DEBUG: "text-subtle",
  INFO: "text-muted",
  WARN: "text-warning",
  ERROR: "text-danger",
};

/**
 * The end of this computer's log, refreshed while open: for reading what happened during
 * a failed connection and copying it to whoever helps, without hunting for the file.
 */
export function LogsPage() {
  const { t } = useTranslation();
  const [tail, setTail] = useState<LogTail | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [level, setLevel] = useState<LevelFilter>("all");
  const [following, setFollowing] = useState(true);
  const boxRef = useRef<HTMLDivElement>(null);

  const load = useCallback(async () => {
    try {
      const next = await appService.readLog();
      setTail((prev) => (prev && sameTail(prev, next) ? prev : next));
      setLoadError(null);
    } catch (e) {
      setLoadError(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") void load();
    }, REFRESH_MS);
    return () => clearInterval(timer);
  }, [load]);

  const lines = useMemo(() => (tail?.lines ?? []).map(parseLogLine), [tail]);
  const shown = useMemo(
    () => lines.filter((l) => (level === "all" || isImportant(l)) && matchesQuery(l, query)),
    [lines, level, query],
  );
  const importantCount = useMemo(() => lines.filter(isImportant).length, [lines]);

  // New lines keep the view at the bottom unless the reader scrolled up.
  useLayoutEffect(() => {
    const box = boxRef.current;
    if (box && following) box.scrollTop = box.scrollHeight;
  }, [shown, following]);

  const onScroll = () => {
    const box = boxRef.current;
    if (!box) return;
    setFollowing(box.scrollHeight - box.scrollTop - box.clientHeight < FOLLOW_SLACK_PX);
  };

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(shown.map((l) => l.raw).join("\n"));
      toast.success(t("logs.copied", { count: shown.length }));
    } catch {
      toast.error(t("logs.copyFailed"));
    }
  };

  const openFolder = () => appService.openLogDir().catch((e) => toast.error(errorMessage(e)));
  const filtering = query.trim() !== "" || level !== "all";

  return (
    <Page wide className="flex h-full flex-col pb-6">
      <PageHeader
        title={t("logs.title")}
        subtitle={t("logs.subtitle")}
        actions={
          <>
            <Button variant="secondary" size="sm" onClick={() => void copy()} disabled={shown.length === 0}>
              <Copy />
              {filtering ? t("logs.copyShown") : t("logs.copy")}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => void openFolder()}>
              <FolderOpen />
              {t("logs.openFolder")}
            </Button>
          </>
        }
      />

      {loadError ? (
        <div className="flex items-center gap-4 border-t border-border py-8" role="alert">
          <p className="text-[13.5px] text-danger">{loadError}</p>
          <Button variant="secondary" size="sm" onClick={() => void load()}>
            {t("app.retry")}
          </Button>
        </div>
      ) : tail === null ? (
        <div className="space-y-2 pt-2">
          <Skeleton className="h-9 w-72" />
          <Skeleton className="h-64" />
        </div>
      ) : lines.length === 0 ? (
        <EmptyState
          className="rounded-lg border border-dashed border-border-strong/70"
          icon={<ScrollText />}
          title={t("logs.empty")}
          hint={t("logs.emptyHint")}
        />
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2 pb-3">
            <div className="relative w-full max-w-[320px]">
              <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-subtle" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("logs.search")}
                aria-label={t("logs.search")}
                className="h-8 pr-8 pl-9 text-[13px]"
              />
              {query && (
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  aria-label={t("logs.clearSearch")}
                  className="absolute top-1/2 right-2 grid size-5 -translate-y-1/2 place-items-center rounded text-subtle hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              )}
            </div>
            <Segmented
              value={level}
              onChange={setLevel}
              ariaLabel={t("logs.levelLabel")}
              options={[
                { value: "all", label: t("logs.levelAll") },
                { value: "important", label: t("logs.levelImportant", { count: importantCount }) },
              ]}
            />
            <p className="ml-auto text-[12px] text-subtle tabular">
              {tail.file}
              {tail.truncated && ` · ${t("logs.truncated", { count: lines.length })}`}
            </p>
          </div>

          <div className="relative min-h-[240px] flex-1">
            <div
              ref={boxRef}
              onScroll={onScroll}
              data-selectable
              role="log"
              aria-label={t("logs.title")}
              tabIndex={0}
              className="tech absolute inset-0 overflow-auto rounded-lg border border-border bg-background/60 py-2 text-[12px] leading-[1.6]"
            >
              {shown.length === 0 ? (
                <p className="px-4 py-6 font-sans text-[13px] text-muted">{t("logs.noMatches")}</p>
              ) : (
                shown.map((line) => <Line key={line.index} line={line} />)
              )}
            </div>
            {!following && shown.length > 0 && (
              <Button
                variant="secondary"
                size="sm"
                className="absolute right-4 bottom-3 shadow-[var(--shadow-pop)]"
                onClick={() => setFollowing(true)}
              >
                <ArrowDown />
                {t("logs.toLatest")}
              </Button>
            )}
          </div>
        </>
      )}
    </Page>
  );
}

function Line({ line }: { line: LogLine }) {
  if (!line.level) {
    return <div className="pr-4 pl-[9.75rem] break-all whitespace-pre-wrap text-muted">{line.message}</div>;
  }
  const important = isImportant(line);
  // One flowing line with a hanging indent (not a grid), so text selected with the mouse
  // copies as one line per record: "16:52:35 INFO session::host …".
  return (
    <div
      className={cn(
        "pr-4 pl-[9.75rem] -indent-[8.75rem] break-words",
        important ? "text-foreground" : "text-foreground/90",
        line.level === "ERROR" && "bg-danger-soft/60",
        line.level === "WARN" && "bg-warning-soft/50",
      )}
    >
      <span className="inline-block w-[4.5rem] indent-0 text-subtle tabular">{line.time}</span>{" "}
      <span className={cn("inline-block w-[3.25rem] indent-0 font-semibold", LEVEL_TONE[line.level])}>{line.level}</span>{" "}
      <span className="text-subtle">{line.area}</span> {line.message}
    </div>
  );
}

function sameTail(a: LogTail, b: LogTail): boolean {
  return (
    a.file === b.file &&
    a.truncated === b.truncated &&
    a.lines.length === b.lines.length &&
    a.lines[a.lines.length - 1] === b.lines[b.lines.length - 1]
  );
}
