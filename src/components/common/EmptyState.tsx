import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Empty list or no results: what will appear here, and the next step. */
export function EmptyState({
  icon,
  title,
  hint,
  action,
  className,
}: {
  icon?: ReactNode;
  title: string;
  hint: string;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex flex-col items-center px-6 py-12 text-center", className)}>
      {icon && (
        <span className="grid size-10 place-items-center rounded-full bg-surface-3 text-muted [&_svg]:size-[18px]" aria-hidden>
          {icon}
        </span>
      )}
      <p className="mt-3 text-[14px] font-semibold">{title}</p>
      <p className="mt-1 max-w-[44ch] text-[13px] leading-relaxed text-muted">{hint}</p>
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}
