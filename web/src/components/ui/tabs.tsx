import * as React from "react";
import * as TabsPrimitive from "@radix-ui/react-tabs";
import { useSlidingChoice } from "@/lib/motion-effects";
import { cn } from "@/lib/utils";

export const Tabs = TabsPrimitive.Root;

export const TabsList = React.forwardRef<
  React.ElementRef<typeof TabsPrimitive.List>,
  React.ComponentPropsWithoutRef<typeof TabsPrimitive.List>
>(({ className, ...props }, ref) => (
  <TabsPrimitive.List
    ref={useSlidingChoice(ref)}
    className={cn(
      "relative inline-flex items-center gap-0.5 rounded-md border border-border bg-bg-base p-0.5",
      className,
    )}
    {...props}
  />
));
TabsList.displayName = TabsPrimitive.List.displayName;

export const TabsTrigger = React.forwardRef<
  React.ElementRef<typeof TabsPrimitive.Trigger>,
  React.ComponentPropsWithoutRef<typeof TabsPrimitive.Trigger>
>(({ className, ...props }, ref) => (
  <TabsPrimitive.Trigger
    ref={ref}
    className={cn(
      "press-scale relative inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded px-2.5 py-1 text-[11px] font-medium text-fg-muted border border-transparent hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-[state=active]:bg-bg-elevated data-[state=active]:text-fg data-[state=active]:border-border-strong",
      className,
    )}
    {...props}
  />
));
TabsTrigger.displayName = TabsPrimitive.Trigger.displayName;

export const TabsContent = React.forwardRef<
  React.ElementRef<typeof TabsPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof TabsPrimitive.Content>
>(({ className, ...props }, ref) => (
  <TabsPrimitive.Content
    ref={ref}
    className={cn("tomo-tab-content focus-visible:outline-none", className)}
    {...props}
  />
));
TabsContent.displayName = TabsPrimitive.Content.displayName;
