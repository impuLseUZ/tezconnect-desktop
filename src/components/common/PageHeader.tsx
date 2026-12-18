import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Reading column for secondary pages. */
export function Page({ children, wide = false, className }: { children: ReactNode; wide?: boolean; className?: string }) {
  return <div className={cn("mx-auto w-full px-8 pt-8 pb-12", wide ? "max-w-[1040px]" : "max-w-[760px]", className)}>{children}</div>;
}

export function PageHeader({ title, subtitle, actions }: { title: string; subtitle?: string; actions?: ReactNode }) {
  return (
    <header className="flex flex-wrap items-end justify-between gap-x-6 gap-y-3 pb-6">
      <div className="min-w-0">
        <h1 className="font-display text-[22px] leading-tight font-semibold tracking-[-0.01em]">{title}</h1>
        {subtitle && <p className="mt-1 max-w-[62ch] text-[13.5px] text-muted">{subtitle}</p>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </header>
  );
}
