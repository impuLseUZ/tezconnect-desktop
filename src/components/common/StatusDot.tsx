import { cn } from "@/lib/utils";

export type DotTone = "online" | "offline" | "warning" | "danger";

const TONE: Record<DotTone, string> = {
  online: "bg-signal shadow-[0_0_0_3px_color-mix(in_oklab,var(--signal)_18%,transparent)]",
  offline: "bg-subtle",
  warning: "bg-warning shadow-[0_0_0_3px_color-mix(in_oklab,var(--warning)_18%,transparent)]",
  danger: "bg-danger shadow-[0_0_0_3px_color-mix(in_oklab,var(--danger)_18%,transparent)]",
};

/** Static state dot. State is also always said in words next to it. */
export function StatusDot({ online, tone, className }: { online?: boolean; tone?: DotTone; className?: string }) {
  const t: DotTone = tone ?? (online ? "online" : "offline");
  return <span aria-hidden className={cn("inline-block size-2 shrink-0 rounded-full", TONE[t], className)} />;
}
