import { CheckCircle, Info, WarningCircle, X } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";

export interface ToastMessage {
  id: string;
  kind: "error" | "success" | "info";
  title: string;
  detail?: string;
}

export function Toasts({
  toasts,
  onDismiss,
}: {
  toasts: ToastMessage[];
  onDismiss: (id: string) => void;
}) {
  if (toasts.length === 0) return null;

  return (
    <div
      aria-live="polite"
      className="fixed top-4 right-4 z-50 flex w-[min(420px,calc(100vw-2rem))] flex-col gap-2 pointer-events-none"
    >
      {toasts.map((t) => (
        <div
          key={t.id}
          role={t.kind === "error" ? "alert" : "status"}
          className={cn(
            "pointer-events-auto flex items-start gap-2.5 rounded-lg border bg-bg-surface p-3 shadow-panel",
            t.kind === "error" && "border-status-danger/45",
            t.kind === "success" && "border-status-ok/40",
            t.kind === "info" && "border-border-strong",
          )}
        >
          {t.kind === "error" ? (
            <WarningCircle className="h-4 w-4 shrink-0 text-status-danger mt-0.5" />
          ) : t.kind === "success" ? (
            <CheckCircle className="h-4 w-4 shrink-0 text-status-ok mt-0.5" />
          ) : (
            <Info className="h-4 w-4 shrink-0 text-accent mt-0.5" />
          )}
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-fg">{t.title}</div>
            {t.detail && (
              <div className="mt-1 break-words whitespace-pre-wrap font-mono text-[11px] leading-snug text-fg-muted max-h-36 overflow-y-auto thin-scroll">
                {t.detail}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={() => onDismiss(t.id)}
            aria-label="Dismiss notification"
            className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-fg-muted hover:bg-bg-hover hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}
