import type { ReactNode } from "react";
import { ShieldWarning } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Button, type ButtonProps } from "@/components/ui/button";
import { Tip } from "@/components/ui/tooltip";

export function Confirmation({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex flex-col gap-3 rounded-lg border border-status-warn/40 bg-status-warn-soft p-4",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function ConfirmationTitle({
  icon,
  children,
  badge,
}: {
  icon?: ReactNode;
  children: ReactNode;
  badge?: ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      {icon ?? (
        <ShieldWarning className="h-4 w-4 shrink-0 text-status-warn" />
      )}
      <span className="text-xs font-semibold text-fg">{children}</span>
      {badge}
    </div>
  );
}

export function ConfirmationRequest({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn(
        "min-w-0 text-xs leading-relaxed text-fg-muted [overflow-wrap:anywhere]",
        className,
      )}>
      {children}
    </div>
  );
}

export function ConfirmationActions({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex flex-wrap items-center gap-2", className)}>
      {children}
    </div>
  );
}

export function ConfirmationAction({
  tooltip,
  ...props
}: ButtonProps & { tooltip?: string }) {
  return (
    <Tip label={tooltip}>
      <span>
        <Button size="sm" {...props} />
      </span>
    </Tip>
  );
}
