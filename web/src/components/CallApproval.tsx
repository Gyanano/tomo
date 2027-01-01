import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import * as api from "@/lib/api";
import { decide, loadApproval, type Approval, type CardData } from "@/lib/callApproval";
import { useI18n } from "@/lib/i18n";
import type { BotProfile } from "@/lib/types";

export function CallApproval({ bot, token, request, onHandled }: {
  bot: BotProfile;
  token: string;
  request: Approval;
  onHandled: (approved: boolean) => void;
}) {
  const { t } = useI18n();
  const [card, setCard] = useState<CardData>();
  const [attempt, setAttempt] = useState(0);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    setFailed(false);
    setCard(undefined);
    void loadApproval(api, token, bot.id, request, controller.signal).then(
      data => { if (!controller.signal.aborted) setCard(data); },
      () => { if (!controller.signal.aborted) setFailed(true); },
    );
    return () => controller.abort();
  }, [token, bot.id, request, attempt]);

  async function submit(approve: boolean) {
    if (!card || busy) return;
    setBusy(true);
    try {
      await decide(api, token, card, approve);
      onHandled(approve);
    } catch {
      setFailed(true);
      setBusy(false);
    }
  }

  const mail = request.kind === "mail";
  const title = mail ? t("call.sendMail") : request.kind === "merge" ? t("call.merge") : t("call.command");
  return (
    <Card data-testid="call-approval" className="shrink-0 rounded-2xl shadow-panel">
      <CardHeader className="px-3 py-2 text-xs font-medium">
        <span role="status" className="[overflow-wrap:anywhere]">{bot.name} · {title}</span>
      </CardHeader>
      {card ? (
        <ScrollArea className="max-h-[30vh]" viewportClassName="[&>div]:!block">
          <CardContent className="flex flex-col gap-1.5 px-3 py-2 text-xs leading-relaxed [overflow-wrap:anywhere]">
            {card.kind !== "mail" && <p>{card.run.project} · {card.run.title}</p>}
            {card.kind === "command" && (
              <>
                <p>{card.question.question}</p>
                <pre dir="ltr" className="select-text whitespace-pre-wrap rounded-md bg-bg-base p-2 font-mono">{card.question.host_command}</pre>
                <p className="text-fg-muted">{t("question.commandHint")}</p>
                {card.question.tainted && <p>{t("question.taintedHint")}</p>}
              </>
            )}
            {card.kind === "merge" && (
              <>
                {card.untrusted && <p>{t("phone.waitsUntrusted")}</p>}
                <p className="text-fg-muted">{t("call.keepChanges")}</p>
              </>
            )}
            {card.kind === "mail" && (
              <>
                <p>{t("mail.from", { address: card.draft.from })}</p>
                <p>{t("mail.to")} · {card.draft.to.join(", ")}</p>
                {!!card.draft.cc.length && <p>{t("mail.cc")} · {card.draft.cc.join(", ")}</p>}
                <p className="font-medium">{t("mail.subject")} · {card.draft.subject}</p>
                <p className="whitespace-pre-wrap">{card.draft.body}</p>
                {card.draft.files.map((file, i) => <p key={i}>{file.name}</p>)}
              </>
            )}
          </CardContent>
        </ScrollArea>
      ) : !failed && <Skeleton className="m-3 h-8" />}
      <CardContent className="flex items-center justify-end gap-2 px-3 py-2">
        {failed ? (
          <>
            <span role="alert" className="mr-auto text-xs">{t("call.checkRequest")}</span>
            <Button size="sm" variant="outline" onClick={() => setAttempt(n => n + 1)}>{t("common.refresh")}</Button>
          </>
        ) : (
          <>
            <Button size="sm" variant="outline" disabled={!card || busy} onClick={() => void submit(false)}>
              {mail ? t("call.drop") : t("thread.reject")}
            </Button>
            <Button variant="default" size="sm" disabled={!card || busy} onClick={() => void submit(true)}>
              {mail ? t("mail.send") : t("call.approve")}
            </Button>
          </>
        )}
      </CardContent>
    </Card>
  );
}
