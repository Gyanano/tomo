import * as React from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium leading-none border whitespace-nowrap shrink-0",
  {
    variants: {
      variant: {
        neutral: "bg-bg-elevated text-fg-muted border-border",
        info: "bg-status-info-soft text-status-info border-status-info/25",
        ok: "bg-status-ok-soft text-status-ok border-status-ok/25",
        warn: "bg-status-warn-soft text-status-warn border-status-warn/25",
        danger:
          "bg-status-danger-soft text-status-danger border-status-danger/25",
        accent: "bg-accent-soft text-accent border-accent/25",
      },
    },
    defaultVariants: {
      variant: "neutral",
    },
  },
);

export interface BadgeProps
  extends React.HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {}

export function Badge({ className, variant, ...props }: BadgeProps) {
  return (
    <span className={cn(badgeVariants({ variant }), className)} {...props} />
  );
}
