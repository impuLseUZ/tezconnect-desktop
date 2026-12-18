import type { KeyboardEvent } from "react";
import { cn } from "@/lib/utils";

/** Compact single-choice control for 2–5 short options. Arrow keys move the choice. */
export function Segmented<T extends string | number>({
  value,
  onChange,
  options,
  ariaLabel,
  tone = "default",
  className,
}: {
  value: T;
  onChange: (value: T) => void;
  options: { value: T; label: string }[];
  ariaLabel: string;
  /** "stage" for use on the dark remote-screen toolbar. */
  tone?: "default" | "stage";
  className?: string;
}) {
  const index = options.findIndex((o) => o.value === value);
  const onKeyDown = (e: KeyboardEvent) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const next = options[(index + step + options.length) % options.length];
    if (next) onChange(next.value);
    const group = e.currentTarget as HTMLElement;
    requestAnimationFrame(() => group.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus());
  };
  return (
    <div
      role="radiogroup"
      aria-label={ariaLabel}
      onKeyDown={onKeyDown}
      className={cn(
        "inline-flex rounded-md p-0.5",
        tone === "stage" ? "bg-white/8" : "border border-border bg-surface-3/60",
        className,
      )}
    >
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={String(o.value)}
            type="button"
            role="radio"
            aria-checked={active}
            tabIndex={active ? 0 : -1}
            onClick={() => onChange(o.value)}
            className={cn(
              "h-7 min-w-11 rounded-[5px] px-3 text-[13px] font-medium transition-colors duration-120 focus-visible:outline-offset-0",
              tone === "stage"
                ? active
                  ? "bg-white/16 text-white"
                  : "text-white/60 hover:text-white"
                : active
                  ? "bg-surface text-foreground shadow-[0_1px_2px_rgb(16_18_24/0.1)]"
                  : "text-muted hover:text-foreground",
            )}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}
