import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

/** Status label: a coloured dot and plain text, no filled pill. */
const badgeVariants = cva(
  "inline-flex items-center gap-1.5 text-[12.5px] font-medium leading-4 whitespace-nowrap before:size-1.5 before:shrink-0 before:rounded-full before:content-['']",
  {
    variants: {
      tone: {
        neutral: "text-muted before:bg-subtle",
        accent: "text-accent-text before:bg-accent",
        signal: "text-signal before:bg-signal",
        warning: "text-warning before:bg-warning",
        danger: "text-danger before:bg-danger",
      },
    },
    defaultVariants: { tone: "neutral" },
  },
);

export interface BadgeProps extends React.HTMLAttributes<HTMLSpanElement>, VariantProps<typeof badgeVariants> {}

export function Badge({ className, tone, ...props }: BadgeProps) {
  return <span className={cn(badgeVariants({ tone }), className)} {...props} />;
}
