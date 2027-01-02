import * as React from "react";
import {
  Group,
  Panel,
  Separator,
  type GroupProps,
  type PanelImperativeHandle,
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

const SLIDE_MS = 260;
/** Widths that the user gave to the side panels, for when one is built anew. */
const widths = new Map<string, number>();

/**
 * Panel at the side of a group that slides in and out. It keeps the width that the user gave it.
 * While it moves, its content keeps its width, so that nothing in it wraps anew.
 */
export function ResizableSidePanel({
  id,
  side,
  open,
  onOpenChange,
  width,
  minWidth,
  maxWidth,
  children,
}: {
  id: string;
  side: "left" | "right";
  open: boolean;
  onOpenChange: (open: boolean) => void;
  width: number;
  minWidth: number;
  maxWidth: number;
  children: React.ReactNode;
}) {
  const panel = React.useRef<PanelImperativeHandle>(null);
  const element = React.useRef<HTMLDivElement>(null);
  const kept = React.useRef(widths.get(id) ?? width);
  const shown = React.useRef(open);
  const [present, setPresent] = React.useState(open);
  const [sliding, setSliding] = React.useState(false);
  // Must not change with `open`: the group lays itself out anew when it does.
  const [first] = React.useState(open ? `${kept.current}px` : "0px");

  // Not a layout effect: the group lays its panels out in one, and would undo what we ask for.
  React.useEffect(() => {
    if (shown.current === open) return undefined;
    shown.current = open;
    const group = element.current?.parentElement;
    if (!open) kept.current = panel.current?.getSize().inPixels || kept.current;
    setPresent(true);
    setSliding(true);
    group?.setAttribute("data-sliding", "");
    if (open) panel.current?.resize(`${kept.current}px`);
    else panel.current?.collapse();
    const timer = window.setTimeout(() => {
      group?.removeAttribute("data-sliding");
      setSliding(false);
      setPresent(open);
    }, SLIDE_MS);
    return () => window.clearTimeout(timer);
  }, [open]);

  // The user can also drag the panel shut, or drag it open from the edge.
  const onResize = () => {
    // Asks the layout, not the width on screen, which is on its way during a slide.
    const dragged = panel.current?.isCollapsed() === false;
    if (dragged) widths.set(id, panel.current?.getSize().inPixels || width);
    if (!panel.current || dragged === shown.current) return;
    shown.current = dragged;
    setPresent(dragged);
    onOpenChange(dragged);
  };

  const handle = <ResizableHandle className={cn(!open && "tomo-resize-handle-off")} />;
  return (
    <>
      {side === "right" && handle}
      <Panel
        id={id}
        panelRef={panel}
        elementRef={element}
        collapsible
        collapsedSize="0px"
        defaultSize={first}
        minSize={`${minWidth}px`}
        maxSize={`${maxWidth}px`}
        groupResizeBehavior="preserve-pixel-size"
        onResize={onResize}
        className={cn("flex min-h-0 min-w-0", side === "left" && "justify-end")}
        style={{ overflow: "hidden" }}
        inert={!open}
      >
        <div
          className="h-full min-h-0 shrink-0"
          style={{ width: sliding || !open ? kept.current : "100%" }}
        >
          {present && children}
        </div>
      </Panel>
      {side === "left" && handle}
    </>
  );
}

export const PanelGroup = ResizablePanelGroup;
export const PanelResizeHandle = ResizableHandle;
export { Panel };
