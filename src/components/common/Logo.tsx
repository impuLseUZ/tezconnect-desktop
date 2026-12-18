import { useId } from "react";
import { cn } from "@/lib/utils";

/** Brand colours from the Tez Connect logo. */
export const BRAND = { blue: "#0E63E6", sky: "#4DB5FB", navy: "#13294B" } as const;

type Tone = "color" | "mono" | "white";

/**
 * Tez Connect mark: two screens facing each other, joined by a bridge. Drawn on a 440×242 grid;
 * each half is one stroked outline cut straight at the inner edge.
 */
export function LogoMark({ className, tone = "color" }: { className?: string; tone?: Tone }) {
  const id = useId();
  const left = tone === "color" ? BRAND.blue : tone === "white" ? "#fff" : "currentColor";
  const right = tone === "color" ? BRAND.sky : left;
  const half = "M196 60 L24 24 V218 L196 182";
  return (
    <svg viewBox="0 0 440 242" aria-hidden className={cn("h-auto w-7", className)}>
      <defs>
        <clipPath id={`${id}-l`}>
          <rect x="-40" y="-40" width="236" height="322" />
        </clipPath>
      </defs>
      <g fill="none" strokeWidth="47" strokeLinejoin="round">
        <path d={half} stroke={left} clipPath={`url(#${id}-l)`} />
        <path d={half} stroke={right} clipPath={`url(#${id}-l)`} transform="matrix(-1 0 0 1 440 0)" />
      </g>
      <rect x="161.5" y="96" width="117" height="50" fill={left} />
    </svg>
  );
}

/** App icon: the white mark on a brand-blue rounded square (same art as the Windows icon). */
export function AppIcon({ className }: { className?: string }) {
  return (
    <span className={cn("grid size-10 place-items-center rounded-[22%] bg-[#0E63E6]", className)} aria-hidden>
      <LogoMark tone="white" className="w-[62%]" />
    </span>
  );
}

/** Mark with the "Tez Connect" wordmark. */
export function Logo({ className }: { className?: string }) {
  return (
    <span className={cn("inline-flex items-center gap-2", className)}>
      <LogoMark className="w-[30px]" />
      <span className="font-display text-[15.5px] font-semibold tracking-[-0.01em] text-[#13294B] dark:text-foreground">Tez Connect</span>
    </span>
  );
}
