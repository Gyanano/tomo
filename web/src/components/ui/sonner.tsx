import { Toaster as Sonner, type ToasterProps } from "sonner";
import type { ResolvedTheme } from "@/lib/types";

export function Toaster({
  theme = "dark",
  ...props
}: ToasterProps & { theme?: ResolvedTheme }) {
  return (
    <Sonner
      theme={theme}
      position="top-right"
      closeButton
      visibleToasts={4}
      gap={8}
      offset={16}
      toastOptions={{
        classNames: {
          toast:
            "group border border-border-strong bg-bg-surface text-fg shadow-panel rounded-lg px-3.5 py-2.5 text-xs",
          title: "text-xs font-medium text-fg",
          description: "text-[11px] text-fg-muted break-words",
          closeButton:
            "!border-border !bg-bg-elevated !text-fg-muted hover:!text-fg hover:!bg-bg-hover",
          success: "!border-status-ok/35",
          error: "!border-status-danger/40",
          info: "!border-accent/35",
          warning: "!border-status-warn/40",
        },
      }}
      {...props}
    />
  );
}

export { toast } from "sonner";
