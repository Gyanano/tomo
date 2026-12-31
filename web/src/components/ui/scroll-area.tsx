import * as React from "react";
import * as ScrollAreaPrimitive from "@radix-ui/react-scroll-area";
import { scrollSideways } from "@/lib/canvas-view";
import { cn } from "@/lib/utils";

export const ScrollArea = React.forwardRef<
  React.ElementRef<typeof ScrollAreaPrimitive.Root>,
  React.ComponentPropsWithoutRef<typeof ScrollAreaPrimitive.Root> & {
    viewportRef?: React.Ref<HTMLDivElement>;
    viewportClassName?: string;
    horizontal?: boolean;
  }
>(
  (
    {
      className,
      children,
      viewportRef,
      viewportClassName,
      horizontal = false,
      ...props
    },
    ref,
  ) => {
    const attachView = React.useCallback(
      (view: HTMLDivElement | null) => {
        const stop = view && horizontal ? scrollSideways(view) : undefined;
        const undo = typeof viewportRef === "function" ? viewportRef(view) : undefined;
        if (viewportRef && typeof viewportRef !== "function") viewportRef.current = view;
        return () => {
          stop?.();
          if (typeof undo === "function") undo();
          else if (typeof viewportRef === "function") viewportRef(null);
          else if (viewportRef) viewportRef.current = null;
        };
      },
      [horizontal, viewportRef],
    );
    return (
      <ScrollAreaPrimitive.Root
        ref={ref}
        className={cn("relative overflow-hidden", className)}
        {...props}
      >
        <ScrollAreaPrimitive.Viewport
          ref={attachView}
          className={cn("h-full max-h-[inherit] w-full rounded-[inherit]", viewportClassName)}
        >
          {children}
        </ScrollAreaPrimitive.Viewport>
        <ScrollBar orientation="vertical" />
        {horizontal && <ScrollBar orientation="horizontal" />}
        <ScrollAreaPrimitive.Corner />
      </ScrollAreaPrimitive.Root>
    );
  },
);
ScrollArea.displayName = ScrollAreaPrimitive.Root.displayName;

export const ScrollBar = React.forwardRef<
  React.ElementRef<typeof ScrollAreaPrimitive.ScrollAreaScrollbar>,
  React.ComponentPropsWithoutRef<typeof ScrollAreaPrimitive.ScrollAreaScrollbar>
>(({ className, orientation = "vertical", ...props }, ref) => (
  <ScrollAreaPrimitive.ScrollAreaScrollbar
    ref={ref}
    orientation={orientation}
    className={cn(
      "flex touch-none select-none transition-colors p-0.5",
      orientation === "vertical" && "h-full w-2 border-l border-transparent",
      orientation === "horizontal" && "h-2 flex-col border-t border-transparent",
      className,
    )}
    {...props}
  >
    <ScrollAreaPrimitive.ScrollAreaThumb className="relative flex-1 rounded-full bg-border-strong hover:bg-fg-subtle" />
  </ScrollAreaPrimitive.ScrollAreaScrollbar>
));
ScrollBar.displayName = ScrollAreaPrimitive.ScrollAreaScrollbar.displayName;
