import type { KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Monitor } from "lucide-react";
import { cn } from "@/lib/utils";
import type { SharedMonitor } from "@/types";

/**
 * Which of the shared computer's monitors is shown: one numbered button each, on the
 * dark session bars of both sides. Nothing to choose with a single monitor.
 */
export function MonitorPicker({
  monitors,
  current,
  onChange,
  className,
}: {
  monitors: SharedMonitor[];
  current: number | null;
  onChange: (index: number) => void;
  className?: string;
}) {
  const { t } = useTranslation();
  if (monitors.length < 2) return null;
  const label = (m: SharedMonitor, i: number) =>
    t(m.primary ? "session.monitor.primary" : "session.monitor.item", { number: i + 1, size: `${m.width}×${m.height}` });
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const buttons = Array.from(e.currentTarget.querySelectorAll("button"));
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    buttons[(at + step + buttons.length) % buttons.length]?.focus();
  };
  return (
    <div
      role="group"
      aria-label={t("session.monitor.choose")}
      onKeyDown={onKeyDown}
      className={cn("inline-flex shrink-0 items-center rounded-md bg-white/8 p-0.5 pl-2", className)}
    >
      <Monitor className="mr-1 size-3.5 shrink-0 text-white/60" aria-hidden />
      {monitors.map((m, i) => (
        <button
          key={i}
          type="button"
          aria-pressed={i === current}
          aria-label={label(m, i)}
          title={label(m, i)}
          onClick={() => i !== current && onChange(i)}
          className={cn(
            "h-6 min-w-7 rounded-[5px] px-2 text-[12.5px] font-medium tabular transition-colors duration-120 focus-visible:outline-white",
            i === current ? "bg-white/16 text-white" : "text-white/60 hover:text-white",
          )}
        >
          {i + 1}
        </button>
      ))}
    </div>
  );
}
