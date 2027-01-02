import { Fragment, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, CaretRight, FileText, Phone, Plus, SpinnerGap, Square, X } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { stepOf } from "@/lib/activity";
import { cn } from "@/lib/utils";
import type { ChatMessage, ChatRun } from "@/lib/types";
import { ReadAloud } from "@/components/ReadAloud";
import { replyWords, stopReading } from "@/lib/readAloud";
import { BotCard } from "@/components/BotCard";
import { MailDraftCard } from "@/components/MailDraftCard";
import { SafeMarkdown } from "@/components/ai/message";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { toast } from "@/components/ui/sonner";
import { ask, channelOf, dropMail, fileOf, phoneSpeech, pick, say, sendMail, type Bot, type Chat, type Computer, type Draft } from "./link";
import { chatKey, draftOf, keepDraft, markRead } from "./store";
import { Face, GroupFace, RunMark, awayWords, explain, shortTime, useRunWords } from "./parts";

const EMPTY: Chat = { messages: [], live: null, queued: null, runs: [] };
const MAX_FILES = 6;
/** Pictures are made smaller before they are sent. */
const MAX_SIDE = 2048;

interface Sending {
  request: string;
  draft: Draft;
  failed: boolean;
  /** ID of the message once it arrived. */
  id: number | null;
}

export function ChatPage({ computer, channel, several, onBack, onCall, onRun }: {
  computer: Computer;
  channel: string;
  several: boolean;
  onBack: () => void;
  onCall: () => void;
  onRun: (id: number) => void;
}) {
  const { t, locale } = useI18n();
  const key = chatKey(computer.id, channel);
  useEffect(() => stopReading, [key]);
  const chat = computer.chats[channel] ?? EMPTY;
  const bot = computer.bots.find((b) => channelOf(b) === channel);
  const group = bot?.kind === "group" ? bot : undefined;
  const members = (group?.members ?? []).flatMap((id) => computer.bots.find((b) => b.kind !== "group" && b.id === id) ?? []);
  const speaker = chat.live && computer.bots.find((b) => b.kind !== "group" && b.id === chat.live?.bot_id);
  const away = awayWords(t, computer, locale);
  const [sending, setSending] = useState<Sending[]>([]);
  const { messages, runs, more, older, loading } = useHistory(computer.id, channel, chat);
  const box = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  const [far, setFar] = useState(false);

  const last = chat.messages.at(-1)?.id;
  useEffect(() => {
    if (last !== undefined && document.visibilityState === "visible") markRead(key, last);
  }, [key, last]);

  const live = away ? null : chat.live;
  const arrived = useMemo(() => new Set(messages.map((m) => m.id)), [messages]);
  const waiting = sending.filter((s) => s.id === null || !arrived.has(s.id));
  useLayoutEffect(() => {
    if (atEnd.current && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [messages, waiting.length, live?.activity]);
  // The keyboard takes half of the page.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      if (atEnd.current) el.scrollTop = el.scrollHeight;
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  const send = useCallback(
    async (draft: Draft, request: string) => {
      stopReading();
      atEnd.current = true;
      const mine = (next: Partial<Sending>) => (all: Sending[]) => all.map((s) => (s.request === request ? { ...s, ...next } : s));
      setSending((all) => (all.some((s) => s.request === request) ? mine({ failed: false })(all) : [...all, { request, draft, failed: false, id: null }]));
      try {
        const id = await say(computer.id, channel, draft, request);
        setSending(mine({ id: id ?? -1 }));
      } catch (err) {
        setSending(mine({ failed: true }));
        toast.error(explain(t, err));
      }
    },
    [computer.id, channel, t],
  );

  const act = (path: "messages/cancel" | "retry") =>
    void ask(computer.id, "POST", `/api/v1/chat/channels/${encodeURIComponent(channel)}/${path}`, {}).catch((err) => toast.error(explain(t, err)));

  const open = computer.tasks.open.filter((run) => run.channel_id === channel);
  const shown = open.find((run) => run.status === "needs_you") ?? open[0];

  return (
    <div className="phone-push phone-top phone-bottom fixed inset-0 z-30 flex flex-col bg-bg-base">
      <header className="flex h-16 shrink-0 items-center gap-2.5 border-b border-border/70 pl-2 pr-4">
        <Button variant="ghost" aria-label={t("phone.back")} onClick={onBack} className="h-11 w-11 rounded-full p-0">
          <ArrowLeft className="h-6 w-6 text-fg" />
        </Button>
        {group ? (
          <GroupFace computer={computer.id} group={group} bots={computer.bots} size={38} faded={computer.state === "offline"} />
        ) : (
          <Face computer={computer.id} bot={bot} size={38} faded={computer.state === "offline"} />
        )}
        <div className="min-w-0 flex-1">
          <div className="truncate text-[17px] font-semibold leading-tight text-fg">{bot?.name ?? t("phone.goneBot")}</div>
          <div className={cn("truncate text-[13px]", live ? "text-status-info" : "text-fg-muted")}>
            {live
              ? `${group && speaker ? `${speaker.name}: ` : ""}${stepOf(live.activity) || t("phone.thinking")}`
              : [group ? t("phone.members", { count: members.length }) : bot?.role, several && computer.name].filter(Boolean).join(" · ")}
          </div>
        </div>
        {bot && !group && (
          <Button variant="ghost" size="icon" className="size-11 rounded-full" disabled={!!away}
            aria-label={t("call.start")} onClick={onCall}>
            <Phone data-icon="inline-start" size={23} />
          </Button>
        )}
      </header>
      <div
        ref={box}
        onScroll={(e) => {
          const el = e.currentTarget;
          const left = el.scrollHeight - el.scrollTop - el.clientHeight;
          atEnd.current = left < 80;
          setFar(left > 600);
          if (el.scrollTop < 200 && more && !loading) void older();
        }}
        className="relative min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-4"
      >
        {loading && <SpinnerGap className="mx-auto mb-4 h-5 w-5 animate-spin text-fg-subtle" />}
        <div className="flex flex-col gap-5">
          {messages.map((message, n) => (
            <Fragment key={message.id}>
              {(n === 0 || message.created_at_ms - messages[n - 1].created_at_ms > 30 * 60_000) && (
                <p className="text-center text-xs text-fg-subtle">{shortTime(message.created_at_ms, locale)}</p>
              )}
              <Message
                message={message}
                author={group && message.role !== "user" ? (members.find((b) => b.id === message.bot_id) ?? null) : undefined}
                computer={computer.id}
                runs={runs}
                open={computer.tasks.open}
                away={!!away}
                onRun={onRun}
                queued={!!chat.queued?.includes(message.id)}
                onRetry={!away && n === messages.length - 1 && !live ? () => act("retry") : undefined}
              />
            </Fragment>
          ))}
          {waiting.map((s) => (
            <div key={s.request} className="flex flex-col items-end gap-1.5">
              <Mine text={s.draft.text} faded={!s.failed} />
              {s.draft.files.length > 0 && (
                <div className="flex flex-wrap justify-end gap-1.5">
                  {s.draft.files.map((file, n) => (
                    <img key={n} src={`data:${file.kind};base64,${file.content}`} alt={file.name} className="h-28 max-w-[60vw] rounded-2xl object-cover opacity-60" />
                  ))}
                </div>
              )}
              {s.failed ? (
                <span className="flex items-center gap-1 text-[13px] text-status-danger">
                  {t("phone.notSent")}
                  <Button variant="ghost" onClick={() => void send(s.draft, s.request)} className="h-9 px-2 text-[13px] text-fg">
                    {t("phone.again")}
                  </Button>
                  <Button variant="ghost" onClick={() => setSending((all) => all.filter((x) => x !== s))} className="h-9 px-2 text-[13px]">
                    {t("phone.drop")}
                  </Button>
                </span>
              ) : (
                <span className="text-xs text-fg-subtle">{t("phone.sending")}</span>
              )}
            </div>
          ))}
          {!away &&
            (computer.tasks.mails ?? [])
              .filter((d) => `bot:${d.bot_id}` === channel)
              .map((draft) => (
                <MailDraftCard
                  key={`${draft.id}-${draft.version}`}
                  draft={draft}
                  touch
                  onSend={(last) => sendMail(computer.id, draft.id, last).then(() => undefined, (err) => void toast.error(explain(t, err)))}
                  onDrop={() => dropMail(computer.id, draft.id).then(() => undefined, (err) => void toast.error(explain(t, err)))}
                />
              ))}
          {live && <Thinking activity={live.activity} />}
          {messages.length + waiting.length === 0 && bot && (
            <p className="px-6 pt-16 text-center text-[15px] leading-relaxed text-fg-muted">{t("phone.emptyChat", { name: bot.name })}</p>
          )}
        </div>
      </div>
      <div className="relative shrink-0 px-3 pb-3">
        {far && (
          <Button
            variant="secondary"
            aria-label={t("phone.toEnd")}
            onClick={() => box.current?.scrollTo({ top: box.current.scrollHeight, behavior: "smooth" })}
            className="absolute -top-14 right-4 h-11 w-11 rounded-full p-0 shadow-panel"
          >
            <ArrowDown className="h-5 w-5" />
          </Button>
        )}
        {shown && !away && <Running run={shown} more={open.length - 1} onOpen={() => onRun(shown.id)} />}
        {away ? (
          <p className="rounded-2xl bg-bg-elevated px-4 py-3 text-sm leading-relaxed text-fg-muted">{away}</p>
        ) : (
          bot && <Writer draftKey={key} members={members} busy={!!live} onSend={(draft) => void send(draft, crypto.randomUUID())} onStop={() => act("messages/cancel")} />
        )}
      </div>
    </div>
  );
}

/** The messages that came so far, and older ones when the user goes back. */
function useHistory(computer: string, channel: string, chat: Chat) {
  const kept = useRef(new Map<number, ChatMessage>());
  const keptRuns = useRef(new Map<number, ChatRun>());
  const [pages, setPages] = useState(0);
  const [end, setEnd] = useState(false);
  const [loading, setLoading] = useState(false);
  const view = useMemo(() => {
    const first = chat.messages[0]?.id ?? Infinity;
    const last = chat.messages.at(-1)?.id ?? -1;
    const now = new Set(chat.messages.map((m) => m.id));
    // A message that the computer removed is removed here too.
    for (const id of kept.current.keys()) {
      if ((id >= first && !now.has(id)) || id > last) kept.current.delete(id);
    }
    for (const message of chat.messages) kept.current.set(message.id, message);
    for (const run of chat.runs) keptRuns.current.set(run.id, run);
    return {
      messages: [...kept.current.values()].sort((a, b) => a.id - b.id),
      runs: new Map(keptRuns.current),
    };
    // `pages` counts what `older` added.
  }, [chat, pages]);
  const older = async () => {
    setLoading(true);
    try {
      const page = await ask<{ messages: ChatMessage[]; runs: ChatRun[]; more: boolean }>(
        computer,
        "GET",
        `/v1/phone/older?channel=${encodeURIComponent(channel)}&before=${view.messages[0]?.id ?? 0}`,
      );
      for (const message of page.messages) kept.current.set(message.id, message);
      for (const run of page.runs) if (!keptRuns.current.has(run.id)) keptRuns.current.set(run.id, run);
      setEnd(!page.more);
      setPages((n) => n + 1);
    } catch {
      // The next pull tries again.
    } finally {
      setLoading(false);
    }
  };
  return { ...view, more: !!chat.more && !end, older, loading };
}

function Mine({ text, faded }: { text: string; faded?: boolean }) {
  if (!text) return null;
  return (
    <p
      className={cn(
        "phone-words max-w-[84%] whitespace-pre-wrap rounded-[20px] rounded-br-md bg-bg-elevated px-4 py-2.5 text-base leading-relaxed text-fg [overflow-wrap:anywhere]",
        faded && "opacity-60",
      )}
    >
      {text}
    </p>
  );
}

function Message({ message, author, computer, runs, open, away, queued, onRun, onRetry }: {
  message: ChatMessage;
  /** Who says it, in a group. `null` for a Bot that left. */
  author?: Bot | null;
  open: ChatRun[];
  away: boolean;
  computer: string;
  runs: Map<number, ChatRun>;
  queued: boolean;
  onRun: (id: number) => void;
  onRetry?: () => void;
}) {
  const { t } = useI18n();
  const event = message.system_event;
  const cards = (message.runs ?? []).map((id) => runs.get(id)).filter((run): run is ChatRun => !!run);
  const files = (message.attachments ?? []).length > 0 && (
    <div className={cn("flex flex-wrap gap-1.5", message.role === "user" && "justify-end")}>
      {message.attachments?.map((file) => (
        <Attachment key={file.id} computer={computer} file={file.file} name={file.filename} picture={file.is_image} />
      ))}
    </div>
  );
  if (event) {
    const failed = event.kind === "turn_failed";
    return (
      <div className="flex flex-col items-center gap-2">
        <p className="rounded-full bg-bg-elevated px-3.5 py-1.5 text-center text-[13px] text-fg-muted">
          {failed
            ? t(event.reason === "rate_limited" ? "phone.noQuota" : event.reason === "stopped" ? "chat.turnStopped" : "phone.failed")
            : event.kind === "plan_started"
              ? t("phone.planStarted", { title: event.title })
              : t("phone.event")}
        </p>
        {failed && onRetry && (
          <Button variant="secondary" onClick={onRetry} className="h-10 rounded-full px-4 text-sm">
            {t("phone.tryAgain")}
          </Button>
        )}
        {cards.map((run) => <RunTile key={run.id} run={run} onOpen={() => onRun(run.id)} />)}
      </div>
    );
  }
  if (message.role === "user") {
    return (
      <div className="flex flex-col items-end gap-1.5">
        {files}
        <Mine text={message.content} />
        {queued && <span className="text-xs text-fg-subtle">{t("phone.queued")}</span>}
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-3">
      {author !== undefined && (
        <p className="-mb-1.5 flex items-center gap-2 text-[13px] font-medium text-fg-muted">
          <Face computer={computer} bot={author ?? undefined} size={22} />
          {message.author_name}
        </p>
      )}
      <div className="phone-words text-fg">
        <div className="phone-markdown">
          <SafeMarkdown text={message.content} />
        </div>
      </div>
      <ReadAloud id={`chat-${message.id}`} text={replyWords(message)} phone={phoneSpeech(computer)} disabled={away} />
      {files}
      {message.cards?.map((card, n) => (
        <BotCard
          key={n}
          card={card}
          from={message.author_name}
          roomy
          disabled={away}
          hasTask={(id) => runs.has(id) || open.some((run) => run.id === id)}
          onTask={onRun}
          onAnswer={async (picks) => {
            try {
              stopReading();
              await pick(computer, message.channel_id, { message: message.id, card: n, picks });
            } catch (err) {
              toast.error(explain(t, err));
            }
          }}
        />
      ))}
      {cards.map((run) => <RunTile key={run.id} run={run} onOpen={() => onRun(run.id)} />)}
    </div>
  );
}

function Attachment({ computer, file, name, picture }: { computer: string; file: string; name: string; picture: boolean }) {
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    if (!picture) return;
    let gone = false;
    fileOf(computer, `/api/v1/chat/attachments/${file}`, true).then((s) => !gone && setSrc(s), () => undefined);
    return () => {
      gone = true;
    };
  }, [computer, file, picture]);
  if (picture) {
    return src ? (
      <img src={src} alt={name} className="max-h-72 max-w-[72vw] rounded-2xl border border-border/60 object-contain" />
    ) : (
      <span className="h-36 w-36 animate-pulse rounded-2xl bg-bg-elevated" />
    );
  }
  return (
    <span className="flex max-w-full items-center gap-2 rounded-2xl bg-bg-elevated px-3.5 py-2.5 text-sm text-fg">
      <FileText className="h-5 w-5 shrink-0 text-fg-muted" />
      <span className="truncate">{name}</span>
    </span>
  );
}

function RunTile({ run, onOpen }: { run: ChatRun; onOpen: () => void }) {
  const words = useRunWords(run);
  return (
    <Button
      variant="secondary"
      onClick={onOpen}
      className="h-auto w-full justify-start gap-3 whitespace-normal rounded-2xl border-border/70 bg-bg-surface px-4 py-3 text-left"
    >
      <RunMark run={run} className="h-[22px] w-[22px]" />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="line-clamp-2 text-[15px] font-medium leading-snug text-fg">{run.title}</span>
        <span className="truncate text-[13px] font-normal text-fg-muted">{words} · {run.project}</span>
      </span>
      <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
    </Button>
  );
}

/** The task that goes on, or waits for the user, right above where the user writes. */
function Running({ run, more, onOpen }: { run: ChatRun; more: number; onOpen: () => void }) {
  const { t } = useI18n();
  const words = useRunWords(run);
  const needs = run.status === "needs_you";
  return (
    <Button
      variant="ghost"
      onClick={onOpen}
      className={cn("mb-2 h-12 w-full justify-start gap-2.5 rounded-2xl px-4 text-left", needs ? "bg-status-warn-soft" : "bg-bg-elevated")}
    >
      <RunMark run={run} />
      <span className="min-w-0 flex-1 truncate text-[15px] font-medium text-fg">{run.title}</span>
      <span className="shrink-0 text-[13px] font-normal text-fg-muted">{more > 0 ? t("phone.andMore", { count: more }) : needs ? t("phone.answer") : words}</span>
    </Button>
  );
}

function Thinking({ activity }: { activity: string }) {
  const { t } = useI18n();
  return (
    <p className="flex items-center gap-2 text-[15px] text-fg-muted" role="status">
      <SpinnerGap className="h-4 w-4 shrink-0 animate-spin" />
      <span className="truncate">{stepOf(activity) || t("phone.thinking")}</span>
    </p>
  );
}

/** A picture as a JPEG that is not larger than it has to be. */
async function shrink(file: File): Promise<Draft["files"][number]> {
  const read = (blob: Blob) =>
    new Promise<string>((done, fail) => {
      const reader = new FileReader();
      reader.onload = () => done(String(reader.result));
      reader.onerror = () => fail(new Error("unreadable"));
      reader.readAsDataURL(blob);
    });
  const whole = await read(file);
  const picture = new Image();
  picture.src = whole;
  await picture.decode();
  const scale = Math.min(1, MAX_SIDE / Math.max(picture.naturalWidth, picture.naturalHeight));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(picture.naturalWidth * scale);
  canvas.height = Math.round(picture.naturalHeight * scale);
  canvas.getContext("2d")?.drawImage(picture, 0, 0, canvas.width, canvas.height);
  const data = canvas.toDataURL("image/jpeg", 0.88);
  return { name: `${file.name.replace(/\.[^.]*$/, "") || "photo"}.jpg`, kind: "image/jpeg", content: data.slice(data.indexOf(",") + 1) };
}

function Writer({ draftKey, members, busy, onSend, onStop }: {
  draftKey: string;
  /** Whom the user can speak to by name, in a group. */
  members: Bot[];
  busy: boolean;
  onSend: (draft: Draft) => void;
  onStop: () => void;
}) {
  const { t } = useI18n();
  const [text, setText] = useState(() => draftOf(draftKey));
  const [files, setFiles] = useState<Draft["files"]>([]);
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  useEffect(() => keepDraft(draftKey, text), [draftKey, text]);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "0";
    el.style.height = `${Math.min(el.scrollHeight, 148)}px`;
  }, [text]);
  const empty = !text.trim() && files.length === 0;
  const send = () => {
    if (empty) return;
    onSend({ text: text.trim(), files });
    setText("");
    setFiles([]);
  };
  const add = async (picked: FileList | null) => {
    for (const file of Array.from(picked ?? []).slice(0, MAX_FILES - files.length)) {
      try {
        const small = await shrink(file);
        setFiles((all) => [...all, small].slice(0, MAX_FILES));
      } catch {
        toast.error(t("phone.badPicture"));
      }
    }
    if (picker.current) picker.current.value = "";
  };
  return (
    <div className="rounded-[26px] border border-border bg-bg-surface p-1.5 focus-within:border-border-strong">
      {members.length > 1 && (
        <div className="flex gap-1.5 overflow-x-auto px-1 pb-1.5 pt-0.5" role="group" aria-label={t("phone.speakTo")}>
          {members.map((bot) => (
            <Button
              key={bot.id}
              variant="secondary"
              disabled={text.includes(`@${bot.name}`)}
              onClick={() => {
                setText((now) => `@${bot.name} ${now}`);
                area.current?.focus();
              }}
              className="h-9 shrink-0 rounded-full px-3.5 text-sm font-normal"
            >
              @{bot.name}
            </Button>
          ))}
        </div>
      )}
      {files.length > 0 && (
        <div className="flex gap-3 overflow-x-auto px-1.5 pb-2 pt-3">
          {files.map((file, n) => (
            <span key={n} className="relative shrink-0">
              <img src={`data:${file.kind};base64,${file.content}`} alt={file.name} className="h-16 w-16 rounded-xl object-cover" />
              <Button
                variant="default"
                aria-label={t("phone.dropPicture")}
                onClick={() => setFiles((all) => all.filter((f) => f !== file))}
                className="absolute -right-2 -top-2 h-7 w-7 rounded-full p-0"
              >
                <X className="h-3.5 w-3.5" />
              </Button>
            </span>
          ))}
        </div>
      )}
      <div className="flex items-end gap-1">
        <input ref={picker} type="file" accept="image/*" multiple hidden onChange={(e) => void add(e.target.files)} /* shadcn-file-input */ />
        <Button variant="ghost" aria-label={t("phone.addPicture")} onClick={() => picker.current?.click()} className="h-11 w-11 rounded-full p-0">
          <Plus className="h-[22px] w-[22px] text-fg" />
        </Button>
        <Textarea
          ref={area}
          rows={1}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("phone.write")}
          aria-label={t("phone.write")}
          className="min-h-0 flex-1 resize-none border-0 bg-transparent px-1 py-[10px] text-base leading-6 shadow-none focus-visible:ring-0"
        />
        {busy && empty ? (
          <Button variant="default" aria-label={t("phone.stop")} onClick={onStop} className="h-11 w-11 rounded-full p-0">
            <Square weight="fill" className="h-4 w-4" />
          </Button>
        ) : (
          <Button variant="default" aria-label={t("phone.send")} disabled={empty} onClick={send} className="h-11 w-11 rounded-full p-0">
            <ArrowUp weight="bold" className="h-5 w-5" />
          </Button>
        )}
      </div>
    </div>
  );
}
