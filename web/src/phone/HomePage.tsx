import { useMemo, type ReactNode } from "react";
import { CaretRight, ChatCircleDots, Desktop, ListChecks, WarningCircle } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { questionText } from "@/lib/question";
import { cn } from "@/lib/utils";
import { stepOf } from "@/lib/activity";
import { Button } from "@/components/ui/button";
import { runStatusText } from "@/components/RunCard";
import { Allowances } from "./Allowances";
import { channelOf, type Bot, type Chat, type Computer, type OpenRun, type Plan } from "./link";
import type { MailDraft, OpenReview } from "@/lib/types";
import { chatKey, useRead } from "./store";
import { Face, GroupFace, RunMark, isAway, oneLine, shortTime, useRunWords } from "./parts";

export type Tab = "chats" | "tasks";

interface Row {
  computer: Computer;
  bot: Bot;
  channel: string;
  chat: Chat | undefined;
  at: number;
  unread: number;
}

interface Task {
  computer: Computer;
  run: OpenRun;
}

/** More than these would push the Bots out of sight. All of them are under the tasks. */
const SHOWN_NEEDS = 3;

/** What needs the user: tasks that wait for an answer. One without quota goes on by itself. */
const needsUser = ({ run }: Task) => run.status === "needs_you" && !run.reason?.startsWith("quota:");

export function HomePage({ computers, tab, onTab, onChat, onRun, onReview, onDevices }: {
  computers: Computer[];
  tab: Tab;
  onTab: (tab: Tab) => void;
  onChat: (computer: string, channel: string) => void;
  onRun: (computer: string, id: number) => void;
  onReview: (computer: string, id: number) => void;
  onDevices: () => void;
}) {
  const { t } = useI18n();
  const read = useRead();
  const rows = useMemo(() => {
    const all = computers.flatMap((computer) =>
      computer.bots.map((bot): Row => {
        const channel = channelOf(bot);
        const chat = computer.chats[channel];
        const seen = read[chatKey(computer.id, channel)] ?? Infinity;
        return {
          computer,
          bot,
          channel,
          chat,
          at: chat?.messages.at(-1)?.created_at_ms ?? 0,
          unread: chat?.messages.filter((m) => m.id > seen && m.role !== "user").length ?? 0,
        };
      }),
    );
    return all.sort((a, b) => Number(isAway(a.computer)) - Number(isAway(b.computer)) || b.at - a.at);
  }, [computers, read]);
  const tasks = useMemo(
    () =>
      computers
        .filter((c) => !isAway(c))
        .flatMap((computer) => computer.tasks.open.map((run): Task => ({ computer, run })))
        .sort((a, b) => b.run.updated_at_ms - a.run.updated_at_ms),
    [computers],
  );
  const needs = tasks.filter(needsUser);
  const reviews = useMemo(
    () => computers.filter((c) => !isAway(c)).flatMap((computer) => (computer.tasks.reviews ?? []).map((review) => ({ computer, review }))),
    [computers],
  );
  const mails = useMemo(
    () => computers.filter((c) => !isAway(c)).flatMap((computer) => (computer.tasks.mails ?? []).map((mail) => ({ computer, mail }))),
    [computers],
  );
  const needed = needs.length + reviews.length + mails.length;
  const unread = rows.reduce((sum, row) => sum + row.unread, 0);
  const several = computers.length > 1;
  const online = computers.filter((c) => c.state === "online").length;
  const allAway = computers.every(isAway);

  return (
    <div className="phone-top phone-bottom flex h-full flex-col bg-bg-base">
      <header className="flex h-16 shrink-0 items-center justify-between gap-3 px-5 pt-1">
        <h1 className="text-[28px] font-bold tracking-tight text-fg">{t(tab === "chats" ? "phone.chats" : "phone.tasks")}</h1>
        <Button
          variant="ghost"
          onClick={onDevices}
          aria-label={t("phone.computers", { on: online, all: computers.length })}
          className="h-11 gap-1.5 rounded-full bg-bg-elevated px-3.5 text-sm text-fg-muted"
        >
          <span className={cn("h-2 w-2 rounded-full", online > 0 ? "bg-status-ok" : "bg-status-warn")} />
          <Desktop className="h-5 w-5" />
          {several && <span className="tabular-nums">{online}/{computers.length}</span>}
        </Button>
      </header>
      <main className="min-h-0 flex-1 overflow-y-auto overscroll-contain pb-4">
        <div className="mx-4 mb-3 empty:hidden">
          <Allowances />
        </div>
        {allAway && (
          <p className="mx-4 mb-3 rounded-2xl bg-status-warn-soft px-4 py-3 text-sm leading-relaxed text-fg">
            {computers.every((c) => c.state === "unpaired") ? t("phone.allUnpaired") : t("phone.allAway")}
          </p>
        )}
        {needed > 0 && (
          <Group title={t("phone.needsYou", { count: needed })}>
            <ul className="mx-4 overflow-hidden rounded-2xl bg-bg-elevated">
              {(tab === "tasks" ? needs : needs.slice(0, SHOWN_NEEDS)).map((task) => (
                <NeedRow key={chatKey(task.computer.id, String(task.run.id))} task={task} onOpen={onRun} />
              ))}
              {mails.map(({ computer, mail }) => (
                <MailRow key={chatKey(computer.id, `m${mail.id}`)} computer={computer} mail={mail} onOpen={() => onChat(computer.id, `bot:${mail.bot_id}`)} />
              ))}
              {reviews.map(({ computer, review }) => (
                <ReviewRow key={chatKey(computer.id, `r${review.id}`)} computer={computer} review={review} onOpen={onReview} />
              ))}
              {tab === "chats" && needs.length > SHOWN_NEEDS && (
                <li>
                  <Button variant="ghost" onClick={() => onTab("tasks")} className="h-12 w-full rounded-none text-[15px]">
                    {t("phone.allNeeds", { count: needs.length })}
                  </Button>
                </li>
              )}
            </ul>
          </Group>
        )}
        {tab === "chats" ? (
          <ul>
            {rows.map((row) => (
              <ChatRow key={chatKey(row.computer.id, row.channel)} row={row} several={several} onOpen={onChat} />
            ))}
            {rows.length === 0 && !allAway && <Empty>{t(online > 0 ? "phone.noBots" : "phone.connectingShort")}</Empty>}
          </ul>
        ) : (
          <TaskList connected={online > 0} tasks={tasks.filter((task) => !needsUser(task))} computers={computers} empty={needed === 0} onOpen={onRun} />
        )}
      </main>
      <nav className="flex shrink-0 gap-2 border-t border-border/70 bg-bg-base px-6 py-1.5">
        <TabButton active={tab === "chats"} count={unread} onClick={() => onTab("chats")} label={t("phone.chats")}>
          <ChatCircleDots weight={tab === "chats" ? "fill" : "regular"} className="h-6 w-6" />
        </TabButton>
        <TabButton active={tab === "tasks"} count={needed} onClick={() => onTab("tasks")} label={t("phone.tasks")}>
          <ListChecks weight={tab === "tasks" ? "bold" : "regular"} className="h-6 w-6" />
        </TabButton>
      </nav>
    </div>
  );
}

function TabButton({ active, count, label, onClick, children }: {
  active: boolean;
  count: number;
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      variant="ghost"
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      className={cn("h-[52px] flex-1 flex-col gap-0.5 rounded-2xl text-[11px]", active ? "text-fg" : "text-fg-subtle")}
    >
      <span className="relative">
        {children}
        {count > 0 && (
          <span className="absolute -right-2.5 -top-1 flex h-[18px] min-w-[18px] items-center justify-center rounded-full bg-status-danger px-1 text-[11px] font-semibold leading-none text-white">
            {count > 99 ? "99+" : count}
          </span>
        )}
      </span>
      {label}
    </Button>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mb-4">
      <h2 className="px-5 pb-2 pt-1 text-[13px] font-medium text-fg-muted">{title}</h2>
      {children}
    </section>
  );
}

const Empty = ({ children }: { children: ReactNode }) => (
  <p className="px-10 py-20 text-center text-[15px] leading-relaxed text-fg-muted">{children}</p>
);

function NeedRow({ task, onOpen }: { task: Task; onOpen: (computer: string, id: number) => void }) {
  const { t } = useI18n();
  const { computer, run } = task;
  const bot = computer.bots.find((b) => b.id === run.bot_id);
  const command = run.ask?.command;
  const words = command ? command : run.ask ? questionText(t, run.ask.question).text : runStatusText(run, t);
  return (
    <li className="border-b border-border/60 last:border-0">
      <Button
        variant="ghost"
        onClick={() => onOpen(computer.id, run.id)}
        className="h-auto w-full justify-start gap-3 whitespace-normal rounded-none px-4 py-3.5 text-left"
      >
        <Face computer={computer.id} bot={bot} size={40} />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="truncate text-[13px] font-normal text-fg-muted">
            {command ? t("phone.wantsToRun", { name: bot?.name ?? "" }) : `${bot?.name ?? ""} · ${run.title}`}
          </span>
          <span className={cn("line-clamp-2 text-[15px] font-medium leading-snug text-fg", command && "font-mono text-[13px]")}>
            {oneLine(words)}
          </span>
        </span>
        <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
      </Button>
    </li>
  );
}

/** Suggestions of a Bot that wait to be judged. */
/** A mail that waits for the user to send it. */
function MailRow({ computer, mail, onOpen }: { computer: Computer; mail: MailDraft; onOpen: () => void }) {
  const { t } = useI18n();
  const bot = computer.bots.find((b) => b.id === mail.bot_id);
  return (
    <li className="border-b border-border/60 last:border-0">
      <Button variant="ghost" onClick={onOpen} className="h-auto w-full justify-start gap-3 whitespace-normal rounded-none px-4 py-3.5 text-left">
        <Face computer={computer.id} bot={bot} size={40} />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="truncate text-[13px] font-normal text-fg-muted">{[bot?.name, t("mail.draft")].filter(Boolean).join(" · ")}</span>
          <span className="line-clamp-2 text-[15px] font-medium leading-snug text-fg">{mail.subject}</span>
          <span className="truncate text-[13px] font-normal text-fg-muted">{mail.to.join(", ")}</span>
        </span>
        <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
      </Button>
    </li>
  );
}

function ReviewRow({ computer, review, onOpen }: {
  computer: Computer;
  review: OpenReview;
  onOpen: (computer: string, id: number) => void;
}) {
  const { t } = useI18n();
  const bot = computer.bots.find((b) => b.id === review.bot_id);
  return (
    <li className="border-b border-border/60 last:border-0">
      <Button
        variant="ghost"
        onClick={() => onOpen(computer.id, review.id)}
        className="h-auto w-full justify-start gap-3 whitespace-normal rounded-none px-4 py-3.5 text-left"
      >
        <Face computer={computer.id} bot={bot} size={40} />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="truncate text-[13px] font-normal text-fg-muted">{[bot?.name, t("review.name")].filter(Boolean).join(" · ")}</span>
          <span className="line-clamp-2 text-[15px] font-medium leading-snug text-fg">{review.title}</span>
          <span className="truncate text-[13px] font-normal text-fg-muted">
            {review.pending > 0 ? t("review.waiting", { count: review.pending }) : t("review.unsent", { count: review.accepted })}
          </span>
        </span>
        <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
      </Button>
    </li>
  );
}

function ChatRow({ row, several, onOpen }: { row: Row; several: boolean; onOpen: (computer: string, channel: string) => void }) {
  const { t, locale } = useI18n();
  const { computer, bot, chat, unread } = row;
  const away = isAway(computer);
  const group = bot.kind === "group";
  const last = chat?.messages.at(-1);
  const live = !away && chat?.live;
  const waits = !away && computer.tasks.open.some((run) => run.channel_id === row.channel && needsUser({ computer, run }));
  const words = live
    ? stepOf(live.activity) || t("phone.thinking")
    : last
      ? last.system_event && !last.content
        ? t("phone.event")
        : `${last.role === "user" ? `${t("phone.you")}: ` : group ? `${last.author_name}: ` : ""}${oneLine(last.content) || t("phone.file")}`
      : group
        ? t("phone.members", { count: bot.members?.length ?? 0 })
        : bot.role;
  const badge = waits && <WarningCircle weight="fill" className="h-[18px] w-[18px] text-status-warn" />;
  return (
    <li>
      <Button
        variant="ghost"
        onClick={() => onOpen(computer.id, row.channel)}
        className="h-auto w-full justify-start gap-3.5 whitespace-normal rounded-none px-5 py-3 text-left"
      >
        {group ? (
          <GroupFace computer={computer.id} group={bot} bots={computer.bots} size={52} faded={away} badge={badge} />
        ) : (
          <Face computer={computer.id} bot={bot} size={52} faded={away} badge={badge} />
        )}
        <span className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="flex min-w-0 items-baseline gap-2">
            <span className={cn("truncate text-[17px] font-semibold", away ? "text-fg-muted" : "text-fg")}>{bot.name}</span>
            {several && <span className="min-w-0 shrink truncate text-xs font-normal text-fg-subtle">{computer.name}</span>}
            <span className="ml-auto shrink-0 text-xs font-normal tabular-nums text-fg-subtle">
              {last && shortTime(last.created_at_ms, locale)}
            </span>
          </span>
          <span className="flex items-center gap-2">
            <span className={cn("min-w-0 flex-1 truncate text-[15px] font-normal", live ? "text-status-info" : "text-fg-muted")}>
              {computer.state === "unpaired" ? t("phone.unpairedShort") : away ? t("phone.awayShort", { time: shortTime(computer.since_ms, locale) }) : words}
            </span>
            {unread > 0 && (
              <span className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full bg-status-danger px-1.5 text-xs font-semibold text-white">
                {unread}
              </span>
            )}
          </span>
        </span>
      </Button>
    </li>
  );
}

function TaskList({ connected, tasks, computers, empty, onOpen }: {
  connected: boolean;
  tasks: Task[];
  computers: Computer[];
  empty: boolean;
  onOpen: (computer: string, id: number) => void;
}) {
  const { t } = useI18n();
  const plans = computers.filter((c) => !isAway(c)).flatMap((computer) => computer.tasks.plans.map((plan) => ({ computer, plan })));
  const done = computers
    .flatMap((computer) =>
      Object.values(computer.chats)
        .flatMap((chat) => chat.runs)
        .filter((run) => run.status !== "working" && run.status !== "needs_you")
        .map((run): Task => ({ computer, run })),
    )
    .sort((a, b) => b.run.updated_at_ms - a.run.updated_at_ms)
    .slice(0, 20);
  if (empty && tasks.length + plans.length + done.length === 0) return connected ? <Empty>{t("phone.noTasks")}</Empty> : null;
  const list = (all: Task[]) => (
    <ul>
      {all.map((task) => (
        <TaskRow key={chatKey(task.computer.id, String(task.run.id))} task={task} onOpen={onOpen} />
      ))}
    </ul>
  );
  return (
    <>
      {tasks.length > 0 && <Group title={t("phone.working")}>{list(tasks)}</Group>}
      {plans.length > 0 && (
        <Group title={t("phone.planned")}>
          <ul>
            {plans.map(({ computer, plan }) => (
              <PlanRow key={chatKey(computer.id, String(plan.id))} computer={computer} plan={plan} onOpen={onOpen} />
            ))}
          </ul>
        </Group>
      )}
      {done.length > 0 && <Group title={t("phone.ended")}>{list(done)}</Group>}
    </>
  );
}

function TaskRow({ task, onOpen }: { task: Task; onOpen: (computer: string, id: number) => void }) {
  const { computer, run } = task;
  const words = useRunWords(run);
  const bot = computer.bots.find((b) => b.id === run.bot_id);
  return (
    <li>
      <Button
        variant="ghost"
        onClick={() => onOpen(computer.id, run.id)}
        className="h-auto w-full items-start justify-start gap-3 whitespace-normal rounded-none px-5 py-3 text-left"
      >
        <RunMark run={run} className="mt-0.5 h-[22px] w-[22px]" />
        <span className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="line-clamp-2 text-base font-medium leading-snug text-fg">{run.title}</span>
          <span className="truncate text-[13px] font-normal text-fg-muted">
            {[words, bot?.name, run.project].filter(Boolean).join(" · ")}
          </span>
        </span>
      </Button>
    </li>
  );
}

function PlanRow({ computer, plan, onOpen }: { computer: Computer; plan: Plan; onOpen: (computer: string, id: number) => void }) {
  const bot = computer.bots.find((b) => b.id === plan.bot_id);
  return (
    <li>
      <Button
        variant="ghost"
        onClick={() => onOpen(computer.id, plan.id)}
        className="h-auto w-full items-start justify-start gap-3 whitespace-normal rounded-none px-5 py-3 text-left"
      >
        <span className="mt-1 h-[18px] w-[18px] shrink-0 rounded-full border-2 border-dashed border-fg-subtle" />
        <span className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="line-clamp-2 text-base font-medium leading-snug text-fg">{plan.title}</span>
          <span className="truncate text-[13px] font-normal text-fg-muted">{[bot?.name, plan.project].filter(Boolean).join(" · ")}</span>
        </span>
      </Button>
    </li>
  );
}
