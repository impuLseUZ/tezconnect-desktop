import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp, FolderOpen, Upload, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tooltip } from "@/components/ui/tooltip";
import { formatSize } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { Transfer } from "@/types";

interface TransfersPanelProps {
  transfers: Transfer[];
  /** Files can be sent now (control allowed, both sides take files). */
  canSend: boolean;
  onSend: () => void;
  onCancel: (key: string) => void;
  onReveal: (path: string) => void;
  onClose: () => void;
  /** Shown under the send button (the viewer can also drop files on the picture). */
  sendHint?: string;
  className?: string;
}

/** Files sent and received in this session, on the dark session chrome. */
export function TransfersPanel({ transfers, canSend, onSend, onCancel, onReveal, onClose, sendHint, className }: TransfersPanelProps) {
  const { t } = useTranslation();
  // Newest first: what just happened is at the top.
  const list = [...transfers].reverse();
  return (
    <aside
      aria-label={t("session.files.title")}
      className={cn(
        "animate-enter z-30 flex w-80 flex-col rounded-lg border border-white/10 bg-[#16171c]/95 text-[12.5px] text-white/80 shadow-xl",
        className,
      )}
    >
      <div className="flex items-center justify-between border-b border-white/8 py-1.5 pr-1.5 pl-3">
        <h2 className="text-[12.5px] font-semibold text-white">{t("session.files.title")}</h2>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("session.files.close")}
          onClick={onClose}
          className="text-white/60 hover:bg-white/10 hover:text-white"
        >
          <X />
        </Button>
      </div>
      {list.length > 0 ? (
        <ul className="max-h-72 overflow-y-auto py-1">
          {list.map((item) => (
            <TransferRow key={item.key} item={item} onCancel={onCancel} onReveal={onReveal} />
          ))}
        </ul>
      ) : (
        <p className="px-3 py-3 leading-relaxed text-white/50">{t("session.files.empty")}</p>
      )}
      <div className="border-t border-white/8 px-3 py-2.5">
        {canSend ? (
          <div className="flex items-center gap-2.5">
            <Button size="sm" onClick={onSend} className="shrink-0">
              <Upload />
              {t("session.files.send")}
            </Button>
            {sendHint && <span className="min-w-0 text-[12px] leading-snug text-white/45">{sendHint}</span>}
          </div>
        ) : (
          <p className="leading-relaxed text-white/50">{t("session.files.off")}</p>
        )}
      </div>
    </aside>
  );
}

function TransferRow({ item, onCancel, onReveal }: { item: Transfer; onCancel: (key: string) => void; onReveal: (path: string) => void }) {
  const { t } = useTranslation();
  const open = item.state === "queued" || item.state === "active";
  const failed = item.state === "failed" || item.state === "refused";
  const percent = item.size > 0 ? Math.min(100, (item.done / item.size) * 100) : 100;
  const status = statusText(item, t);
  const Direction = item.incoming ? ArrowDown : ArrowUp;
  return (
    <li className="group flex items-start gap-2.5 px-3 py-2">
      <Direction
        className={cn("mt-0.5 size-3.5 shrink-0", item.state === "done" ? "text-signal" : "text-white/45")}
        aria-label={t(item.incoming ? "session.files.incoming" : "session.files.outgoing")}
      />
      <div className="min-w-0 flex-1">
        <p className="truncate text-[12.5px] text-white" title={item.name}>
          {item.name}
        </p>
        {item.state === "active" ? (
          <div className="mt-1.5">
            <div
              className="h-1 overflow-hidden rounded-full bg-white/10"
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(percent)}
              aria-label={item.name}
            >
              <div className="h-full rounded-full bg-accent transition-[width] duration-200" style={{ width: `${percent}%` }} />
            </div>
            <p className="mt-1 text-[11.5px] text-white/50 tabular">{status}</p>
          </div>
        ) : (
          <p className={cn("mt-0.5 text-[11.5px]", failed ? "text-warning" : "text-white/50")}>{status}</p>
        )}
      </div>
      {open && (
        <Tooltip content={t("session.files.cancel")} side="left">
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={`${t("session.files.cancel")}: ${item.name}`}
            onClick={() => onCancel(item.key)}
            className="-mt-0.5 shrink-0 text-white/55 hover:bg-white/10 hover:text-white"
          >
            <X />
          </Button>
        </Tooltip>
      )}
      {item.state === "done" && item.incoming && item.path && (
        <Tooltip content={t("session.files.show")} side="left">
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={`${t("session.files.show")}: ${item.name}`}
            onClick={() => onReveal(item.path!)}
            className="-mt-0.5 shrink-0 text-white/55 hover:bg-white/10 hover:text-white"
          >
            <FolderOpen />
          </Button>
        </Tooltip>
      )}
    </li>
  );
}

function statusText(item: Transfer, t: (key: string, options?: Record<string, unknown>) => string): string {
  const size = formatSize(item.size);
  switch (item.state) {
    case "queued":
      return `${t("session.files.state.queued")} · ${size}`;
    case "active":
      return t("session.files.progress", {
        done: formatSize(item.done),
        total: size,
      });
    case "done":
      return `${t(item.incoming ? "session.files.state.doneIn" : "session.files.state.doneOut")} · ${size}`;
    case "failed":
      return t(item.incoming ? "session.files.state.failedIn" : "session.files.state.failedOut");
    default:
      return t(`session.files.state.${item.state}`);
  }
}
