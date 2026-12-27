import { CheckCircle, Info, WarningCircle, X } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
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
  const { t } = useI18n();
  if (toasts.length === 0) return null;

  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed right-4 top-4 z-50 flex w-[min(420px,calc(100vw-2rem))] flex-col gap-2"
    >
      {toasts.map((toast) => (
        <div
          key={toast.id}
          role={toast.kind === "error" ? "alert" : "status"}
          className={cn(
            "pointer-events-auto flex items-start gap-2.5 rounded-lg border bg-bg-surface p-3 shadow-panel",
            toast.kind === "error" && "border-status-danger/45",
            toast.kind === "success" && "border-status-ok/40",
            toast.kind === "info" && "border-border-strong",
          )}
        >
          {toast.kind === "error" ? (
            <WarningCircle className="mt-0.5 h-4 w-4 shrink-0 text-status-danger" />
          ) : toast.kind === "success" ? (
            <CheckCircle className="mt-0.5 h-4 w-4 shrink-0 text-status-ok" />
          ) : (
            <Info className="mt-0.5 h-4 w-4 shrink-0 text-accent" />
          )}
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-fg">{toast.title}</div>
            {toast.detail && (
              <div className="mt-1 max-h-36 overflow-y-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-snug text-fg-muted thin-scroll">
                {toast.detail}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={() => onDismiss(toast.id)}
            aria-label={t("common.dismissNotification")}
            className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-fg-muted hover:bg-bg-hover hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}
