import { useEffect, useState } from "react";
import { useI18n } from "@/lib/i18n";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";

export interface RejectTarget {
  attemptId?: number;
  requestId?: number;
  dedupeKey?: string;
  summary: string;
}

export function RejectDialog({
  target,
  busy,
  onOpenChange,
  onSubmit,
}: {
  target: RejectTarget | null;
  busy: boolean;
  onOpenChange: (open: boolean) => void;
  onSubmit: (target: RejectTarget, comment: string) => void;
}) {
  const { t } = useI18n();
  const [comment, setComment] = useState("");

  useEffect(() => {
    if (target) setComment("");
  }, [target]);

  const handleConfirm = () => {
    if (!target) return;
    onSubmit(target, comment.trim() || t("reject.defaultComment"));
  };

  return (
    <Dialog open={Boolean(target)} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("reject.title")}</DialogTitle>
          <DialogDescription>
            {target?.summary || t("reject.defaultDescription")}
          </DialogDescription>
        </DialogHeader>
        <div className="p-4">
          <label
            htmlFor="reject-comment"
            className="mb-1.5 block text-[11px] font-medium text-fg-muted"
          >
            {t("reject.feedbackLabel")}
            {typeof target?.attemptId === "number"
              ? ` #${target.attemptId}`
              : ""}
          </label>
          <Textarea
            id="reject-comment"
            autoFocus
            value={comment}
            onChange={(e) => setComment(e.target.value)}
            placeholder={t("reject.placeholder")}
            rows={4}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                e.preventDefault();
                handleConfirm();
              }
            }}
          />
        </div>
        <DialogFooter>
          <Button
            variant="ghost"
            onClick={() => onOpenChange(false)}
            disabled={busy}
          >
            {t("common.cancel")}
          </Button>
          <Button variant="danger" onClick={handleConfirm} disabled={busy}>
            {busy ? t("reject.confirming") : t("reject.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
