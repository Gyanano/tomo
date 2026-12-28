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
import { SafeMarkdown } from "@/components/ai/message";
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

  const isApprovalReject = typeof target?.requestId === "number";

  const handleConfirm = () => {
    const trimmed = comment.trim();
    if (!target || !trimmed) return;
    onSubmit(target, trimmed);
  };

  return (
    <Dialog open={Boolean(target)} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {isApprovalReject
              ? t("reject.approvalTitle")
              : t("reject.abortTitle")}
          </DialogTitle>
          <DialogDescription asChild>
            <div className="max-h-48 overflow-y-auto [overflow-wrap:anywhere] thin-scroll">
              <SafeMarkdown
                text={
                  target?.summary ||
                  (isApprovalReject
                    ? t("reject.approvalDesc")
                    : t("reject.abortDesc"))
                }
              />
            </div>
          </DialogDescription>
        </DialogHeader>
        <div className="p-4">
          <label
            htmlFor="reject-comment"
            className="mb-1.5 block text-[11px] font-medium text-fg-muted"
          >
            {isApprovalReject
              ? t("reject.feedbackLabel")
              : t("reject.abortReasonLabel")}
            {typeof target?.attemptId === "number"
              ? ` #${target.attemptId}`
              : ""}
          </label>
          <Textarea
            id="reject-comment"
            autoFocus
            value={comment}
            onChange={(e) => setComment(e.target.value)}
            placeholder={
              isApprovalReject
                ? t("reject.placeholder")
                : t("reject.abortPlaceholder")
            }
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
          <Button
            variant="danger"
            onClick={handleConfirm}
            disabled={busy || comment.trim().length === 0}
          >
            {busy
              ? t("reject.confirming")
              : isApprovalReject
                ? t("reject.approvalConfirm")
                : t("reject.abortConfirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
