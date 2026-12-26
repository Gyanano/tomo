import { useEffect, useState } from "react";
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
  const [comment, setComment] = useState("");

  useEffect(() => {
    if (target) setComment("");
  }, [target]);

  const handleConfirm = () => {
    if (!target) return;
    onSubmit(target, comment.trim() || "Rejected by arbiter");
  };

  return (
    <Dialog open={Boolean(target)} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Reject with Comment</DialogTitle>
          <DialogDescription>
            {target?.summary || "Provide guidance for the agent before rejecting."}
          </DialogDescription>
        </DialogHeader>
        <div className="p-4">
          <label
            htmlFor="reject-comment"
            className="mb-1.5 block text-[11px] font-medium text-fg-muted"
          >
            Feedback for attempt
            {typeof target?.attemptId === "number" ? ` #${target.attemptId}` : ""}
          </label>
          <Textarea
            id="reject-comment"
            autoFocus
            value={comment}
            onChange={(e) => setComment(e.target.value)}
            placeholder="Explain what should be changed or why this action is rejected..."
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
            Cancel
          </Button>
          <Button variant="danger" onClick={handleConfirm} disabled={busy}>
            {busy ? "Rejecting..." : "Reject"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
