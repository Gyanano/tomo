import {
  Group,
  Panel,
  Separator,
  type GroupProps,
  type PanelProps,
  type SeparatorProps,
} from "react-resizable-panels";
import { cn } from "@/lib/utils";

export function ResizablePanelGroup({
  className,
  ...props
}: GroupProps) {
  return (
    <Group
      className={cn("flex h-full w-full min-h-0 min-w-0", className)}
      {...props}
    />
  );
}

export function ResizablePanel({ className, ...props }: PanelProps) {
  return (
    <Panel
      className={cn("min-h-0 min-w-0 overflow-hidden", className)}
      {...props}
    />
  );
}

export function ResizableHandle({
  className,
  ...props
}: SeparatorProps) {
  return (
    <Separator
      className={cn(
        "tomo-resize-handle shrink-0 focus-visible:outline-none focus-visible:bg-accent",
        className,
      )}
      {...props}
    />
  );
}

export const PanelGroup = ResizablePanelGroup;
export const PanelResizeHandle = ResizableHandle;
export { Panel };
