import { useState } from "react";
import { EnvelopeSimple, Paperclip, PencilSimple, SpinnerGap } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import type { MailDraft, MailFinal } from "@/lib/types";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";

const list = (text: string) => text.split(/[,;，；\s]+/).filter(Boolean);

const sizeOf = (bytes: number) => (bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`);

/** A mail that a Bot wrote. It leaves only when the user sends it here, as they see it. */
export function MailDraftCard({ draft, disabled, touch, onSend, onDrop, className }: {
  draft: MailDraft;
  disabled?: boolean;
  /** On a phone a finger slips, so sending takes a second tap. */
  touch?: boolean;
  onSend: (last: MailFinal) => Promise<void>;
  onDrop: () => Promise<void>;
  className?: string;
}) {
  const { t } = useI18n();
  const [edit, setEdit] = useState<{ to: string; cc: string; subject: string; body: string } | null>(null);
  const [sure, setSure] = useState<"send" | "drop" | null>(null);
  const [busy, setBusy] = useState(false);
  const last: MailFinal = {
    version: draft.version,
    to: edit ? list(edit.to) : draft.to,
    cc: edit ? list(edit.cc) : draft.cc,
    subject: edit?.subject ?? draft.subject,
    body: edit?.body ?? draft.body,
  };
  const sending = draft.state === "sending" || busy;
  const off = disabled || sending;
  const act = async (what: "send" | "drop") => {
    if (touch && sure !== what) {
      setSure(what);
      return;
    }
    setBusy(true);
    await (what === "send" ? onSend(last) : onDrop()).finally(() => {
      setBusy(false);
      setSure(null);
    });
  };
  const small = touch ? "text-[13px]" : "text-[11px]";
  const usual = touch ? "text-[15px]" : "text-xs";
  const button = touch ? "h-11 flex-1 text-[15px]" : "";
  const problem =
    draft.state !== "failed"
      ? null
      : draft.problem === "mail_unsure"
        ? t("mail.unsure")
        : draft.problem === "mail_refused"
          ? t("mail.noSignIn")
          : t(draft.problem === "mail_rejected" ? "mail.rejected" : "mail.away", { reason: draft.words || "-" });
  const field = (label: string, key: "to" | "cc" | "subject") => (
    <div className="flex items-center gap-2">
      <span className={cn("w-12 shrink-0 text-fg-subtle", small)}>{label}</span>
      {edit ? (
        <Input value={edit[key]} aria-label={label} onChange={(e) => setEdit({ ...edit, [key]: e.target.value })} className={cn("min-w-0 flex-1", touch ? "h-11 text-base" : "h-7")} />
      ) : (
        <span className={cn("min-w-0 flex-1 text-fg [overflow-wrap:anywhere]", usual, key === "subject" && "font-semibold")}>
          {key === "subject" ? draft.subject : draft[key].join(", ")}
        </span>
      )}
    </div>
  );
  return (
    <Card data-testid={`mail-draft-${draft.id}`} className={cn("flex flex-col overflow-hidden", className)}>
      <div className={cn("flex items-center gap-2 border-b border-border/60 px-3.5 py-2", small)}>
        <EnvelopeSimple className="h-4 w-4 shrink-0 text-fg-muted" />
        <span className="font-medium text-fg">{t("mail.draft")}</span>
        <span className="min-w-0 flex-1 truncate text-right text-fg-subtle" title={draft.from}>
          {t("mail.from", { address: draft.from })}
        </span>
      </div>
      <div className="flex flex-col gap-1.5 px-3.5 py-3">
        {field(t("mail.to"), "to")}
        {(edit || draft.cc.length > 0) && field(t("mail.cc"), "cc")}
        {field(t("mail.subject"), "subject")}
        {edit ? (
          <Textarea value={edit.body} rows={9} aria-label={t("mail.body")} onChange={(e) => setEdit({ ...edit, body: e.target.value })} className={cn("mt-1 resize-y", touch ? "text-base" : "text-xs")} />
        ) : (
          <p className={cn("thin-scroll mt-1 max-h-72 overflow-y-auto whitespace-pre-wrap border-t border-border/60 pt-2.5 leading-relaxed text-fg [overflow-wrap:anywhere]", usual)}>{draft.body}</p>
        )}
        {draft.files.map((file, n) => (
          <span key={n} className={cn("flex items-center gap-1.5 text-fg-muted", small)}>
            <Paperclip className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 truncate">{file.name}</span>
            <span className="shrink-0 text-fg-subtle">{sizeOf(file.size)}</span>
          </span>
        ))}
        {problem && <p role="alert" className={cn("leading-snug text-status-danger [overflow-wrap:anywhere]", small)}>{problem}</p>}
      </div>
      <div className={cn("flex items-center gap-2 border-t border-border/60 px-3.5 py-2.5", !touch && "justify-end")}>
        {!touch && !edit && (
          <Button variant="ghost" size="sm" type="button" disabled={off} onClick={() => void act("drop")} className="mr-auto">
            {t("mail.drop")}
          </Button>
        )}
        {touch && !edit && (
          <Button variant={sure === "drop" ? "danger" : "ghost"} type="button" disabled={off} onClick={() => void act("drop")} className={button}>
            {t(sure === "drop" ? "mail.dropSure" : "mail.drop")}
          </Button>
        )}
        <Button
          variant="outline"
          size={touch ? "default" : "sm"}
          type="button"
          disabled={off}
          onClick={() => {
            setSure(null);
            setEdit(edit ? null : { to: draft.to.join(", "), cc: draft.cc.join(", "), subject: draft.subject, body: draft.body });
          }}
          className={button}
        >
          {!edit && !touch && <PencilSimple className="h-3.5 w-3.5" />}
          {t(edit ? "mail.undo" : "mail.edit")}
        </Button>
        <Button variant="default" size={touch ? "default" : "sm"} type="button" disabled={off || last.to.length === 0 || !last.subject.trim() || !last.body.trim()} onClick={() => void act("send")} className={button}>
          {sending && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
          {t(sending ? "mail.sending" : sure === "send" ? "mail.sendSure" : draft.state === "failed" ? "mail.again" : "mail.send")}
        </Button>
      </div>
    </Card>
  );
}
