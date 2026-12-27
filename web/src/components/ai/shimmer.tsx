import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

export function Shimmer({
  children,
  className,
  active = true,
}: {
  children: ReactNode;
  className?: string;
  active?: boolean;
}) {
  return (
    <span
      className={cn(active ? "tomo-shimmer" : "text-fg-muted", className)}
    >
      {children}
    </span>
  );
}
