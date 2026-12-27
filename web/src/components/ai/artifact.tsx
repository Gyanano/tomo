import type { ReactNode } from "react";
import { cn } from "@/lib/utils";
import { Button, type ButtonProps } from "@/components/ui/button";

export function Artifact({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex h-full w-full min-w-0 flex-col bg-bg-surface",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function ArtifactHeader({
  dragRegion = false,
  className,
  children,
}: {
  dragRegion?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      data-tauri-drag-region={dragRegion ? "" : undefined}
      className={cn(
        "flex items-center justify-between gap-2 border-b border-border px-3 py-2.5",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function ArtifactTitle({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className={cn("truncate text-xs font-semibold text-fg", className)}>
      {children}
    </span>
  );
}

export function ArtifactDescription({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className={cn("truncate text-[10px] text-fg-subtle", className)}>
      {children}
    </span>
  );
}

export function ArtifactActions({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("flex shrink-0 items-center gap-1", className)} data-no-drag>
      {children}
    </div>
  );
}

export function ArtifactAction({ ...props }: ButtonProps) {
  return <Button variant="ghost" size="icon-sm" {...props} />;
}

export function ArtifactContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("min-h-0 min-w-0 flex-1 overflow-hidden", className)}>
      {children}
    </div>
  );
}
