import { Component, useState, type ReactNode } from "react";
import { CaretRight, CheckCircle, Circle, CircleHalf, PencilSimple, SpinnerGap, WarningCircle } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { CardBlock, CardPicks, ChatCard } from "@/lib/types";
import { SafeMarkdown } from "@/components/ai/message";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { Textarea } from "@/components/ui/textarea";

type Choices = Extract<CardBlock, { kind: "choices" }>;
type Steps = Extract<CardBlock, { kind: "steps" }>;

const KINDS = new Set<string>(["text", "choices", "facts", "steps", "bars"]);

interface BotCardProps {
  card: ChatCard;
  /** Name of the Bot that shows it. */
  from: string;
  /** Larger, for a finger. */
  roomy?: boolean;
  disabled?: boolean;
  hasTask: (id: number) => boolean;
  onTask: (id: number) => void;
  onAnswer: (picks: CardPicks) => Promise<void>;
}

/** What a Bot wants to show or ask. The Bot only gives the data: a click says something for the
 * user or opens a task, and never does anything else. */
export function BotCard({ card, from, roomy = false, disabled = false, hasTask, onTask, onAnswer }: BotCardProps) {
  const { t } = useI18n();
  const [picks, setPicks] = useState<CardPicks>({});
  const [sending, setSending] = useState(false);
  // A newer Tomo on another device may show what this one cannot draw.
  const blocks = card.v === 1 && card.blocks.every((b) => KINDS.has(b.kind)) ? card.blocks : null;
  const choices = (blocks ?? []).filter((b): b is Choices => b.kind === "choices");
  const shown = card.answer?.picks ?? picks;
  const said = (id: string) => (shown[id] ?? []).filter((w) => w.trim());
  const ready = choices.every((c) => said(c.id).length > 0);
  const send = async () => {
    setSending(true);
    try {
      await onAnswer(Object.fromEntries(choices.map((c) => [c.id, said(c.id)])));
    } finally {
      setSending(false);
    }
  };
  const words = roomy ? "text-[15px] leading-relaxed" : "text-xs leading-relaxed";
  return (
    <Card data-testid="bot-card" className={cn("w-full max-w-[560px] overflow-hidden", roomy && "rounded-2xl")}>
      <div className={cn("flex flex-col", roomy ? "gap-4 p-4" : "gap-3.5 p-3.5")}>
        {card.title && <h3 className={cn("font-semibold text-fg [overflow-wrap:anywhere]", roomy ? "text-[17px]" : "text-[13px]")}>{card.title}</h3>}
        {blocks === null ? (
          <Plain text={card.text} className={words} />
        ) : (
          <Guard instead={<Plain text={card.text} className={words} />}>
            {blocks.map((block, n) => {
              switch (block.kind) {
                case "text":
                  return <Plain key={n} text={block.text} className={words} />;
                case "choices":
                  return (
                    <ChoicesBlock
                      key={n}
                      block={block}
                      said={shown[block.id] ?? []}
                      locked={disabled || sending || !!card.answer}
                      answered={!!card.answer}
                      roomy={roomy}
                      onSay={(next) => setPicks((all) => ({ ...all, [block.id]: next }))}
                    />
                  );
                case "facts":
                  return <FactsBlock key={n} block={block} className={words} />;
                case "steps":
                  return <StepsBlock key={n} block={block} roomy={roomy} hasTask={hasTask} onTask={onTask} />;
                case "bars":
                  return <BarsBlock key={n} block={block} className={words} />;
              }
            })}
          </Guard>
        )}
      </div>
      {choices.length > 0 && (
        <div className={cn("flex items-center justify-between gap-3 border-t border-border/60", roomy ? "px-4 py-3" : "px-3.5 py-2.5")}>
          <span className={cn("min-w-0 text-fg-subtle", roomy ? "text-[13px]" : "text-[11px]")}>
            {card.answer ? t("card.answered") : t("card.goesTo", { name: from })}
          </span>
          {!card.answer && (
            <Button
              variant="default"
              size="sm"
              type="button"
              data-testid="card-send"
              disabled={disabled || sending || !ready}
              onClick={() => void send()}
              className={cn("shrink-0", roomy && "h-11 rounded-full px-5 text-[15px]")}
            >
              {sending && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
              {t("card.send")}
            </Button>
          )}
        </div>
      )}
    </Card>
  );
}

function Plain({ text, className }: { text: string; className: string }) {
  if (!text) return null;
  return (
    <div className={cn("text-fg-muted [overflow-wrap:anywhere]", className)}>
      <SafeMarkdown text={text} />
    </div>
  );
}

function ChoicesBlock({ block, said, locked, answered, roomy, onSay }: {
  block: Choices;
  said: string[];
  locked: boolean;
  answered: boolean;
  roomy: boolean;
  onSay: (next: string[]) => void;
}) {
  const { t } = useI18n();
  const labels = new Set(block.options.map((o) => o.label));
  const own = said.find((w) => !labels.has(w));
  const writing = own !== undefined;
  const pick = (label: string) => {
    if (!block.multi) return onSay([label]);
    onSay(said.includes(label) ? said.filter((w) => w !== label) : [...said, label]);
  };
  const write = (text: string) => onSay(block.multi ? [...said.filter((w) => labels.has(w)), text] : [text]);
  return (
    <div role={block.multi ? "group" : "radiogroup"} aria-label={block.title} className={cn("flex flex-col", roomy ? "gap-2.5" : "gap-1.5")}>
      {block.title && <p className={cn("font-medium text-fg", roomy ? "text-[15px]" : "text-xs")}>{block.title}</p>}
      {block.options.map((option) => {
        const picked = said.includes(option.label);
        const Mark = picked ? CheckCircle : Circle;
        return (
          <Button
            key={option.label}
            type="button"
            variant="outline"
            role={block.multi ? "checkbox" : "radio"}
            aria-checked={picked}
            disabled={locked || option.disabled}
            onClick={() => pick(option.label)}
            className={cn(
              "h-auto w-full items-start justify-start gap-2.5 whitespace-normal text-left font-normal",
              roomy ? "rounded-2xl px-3.5 py-3" : "rounded-lg px-3 py-2",
              picked && "border-accent bg-accent-soft hover:border-accent hover:bg-accent-soft",
              answered && picked && "disabled:opacity-100",
            )}
          >
            <Mark weight={picked ? "fill" : "regular"} className={cn("shrink-0", roomy ? "h-[22px] w-[22px]" : "mt-px h-4 w-4", picked ? "text-accent" : "text-fg-subtle")} />
            <span className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className={cn("flex flex-wrap items-center gap-x-2 gap-y-1 font-medium text-fg [overflow-wrap:anywhere]", roomy ? "text-base" : "text-xs")}>
                {option.color && <span aria-hidden className={cn("shrink-0 rounded-full ring-1 ring-border-strong", roomy ? "h-5 w-5" : "h-4 w-4")} style={{ backgroundColor: option.color }} />}
                {option.label}
                {option.badge && <Badge variant="neutral">{option.badge}</Badge>}
              </span>
              {option.note && <span className={cn("text-fg-muted [overflow-wrap:anywhere]", roomy ? "text-sm" : "text-[11px] leading-relaxed")}>{option.note}</span>}
            </span>
          </Button>
        );
      })}
      {answered
        ? own && <p className={cn("rounded-lg border border-accent bg-accent-soft px-3 py-2 text-fg [overflow-wrap:anywhere]", roomy ? "text-base" : "text-xs")}>{own}</p>
        : block.other &&
          (writing ? (
            <Textarea
              autoFocus
              value={own}
              disabled={locked}
              maxLength={2000}
              onChange={(e) => write(e.target.value)}
              placeholder={t("question.freeTextPlaceholder")}
              aria-label={t("card.own")}
              className={cn("resize-none", roomy ? "h-24 rounded-2xl p-3.5 text-base" : "h-16 text-xs")}
            />
          ) : (
            <Button
              type="button"
              variant="ghost"
              disabled={locked}
              onClick={() => write("")}
              className={cn("justify-start gap-2.5 font-normal text-fg-muted", roomy ? "h-12 rounded-2xl px-3.5 text-[15px]" : "h-8 rounded-lg px-3 text-xs")}
            >
              <PencilSimple className={roomy ? "h-[22px] w-[22px]" : "h-4 w-4"} />
              {t("card.own")}
            </Button>
          ))}
    </div>
  );
}

function FactsBlock({ block, className }: { block: Extract<CardBlock, { kind: "facts" }>; className: string }) {
  const columns = block.columns ?? [];
  return (
    <div
      role="table"
      className={cn("grid gap-x-4 gap-y-2", className)}
      style={{ gridTemplateColumns: `fit-content(34%) repeat(${Math.max(1, columns.length)}, minmax(0, 1fr))` }}
    >
      {columns.length > 0 && (
        <div role="row" className="contents">
          <span role="cell" />
          {columns.map((head) => (
            <span key={head} role="columnheader" className="font-semibold text-fg [overflow-wrap:anywhere]">{head}</span>
          ))}
        </div>
      )}
      {block.items.map((fact, n) => (
        <div key={n} role="row" className="contents">
          <span role="rowheader" className="text-fg-muted [overflow-wrap:anywhere]">{fact.label}</span>
          {fact.values.map((value, i) => (
            <span key={i} role="cell" className="text-fg [overflow-wrap:anywhere]">{value}</span>
          ))}
        </div>
      ))}
    </div>
  );
}

const STEP_MARKS = {
  todo: [Circle, "text-fg-subtle", "card.todo"],
  running: [CircleHalf, "text-status-info", "card.running"],
  done: [CheckCircle, "text-status-ok", "card.done"],
  blocked: [WarningCircle, "text-status-warn", "card.blocked"],
} as const;

function StepsBlock({ block, roomy, hasTask, onTask }: {
  block: Steps;
  roomy: boolean;
  hasTask: (id: number) => boolean;
  onTask: (id: number) => void;
}) {
  const { t } = useI18n();
  return (
    <ol className={cn("flex flex-col", roomy ? "-mx-1" : "-mx-1.5")}>
      {block.items.map((step, n) => {
        const [Mark, color, state] = STEP_MARKS[step.state] ?? STEP_MARKS.todo;
        const task = step.task;
        const row = (
          <>
            <Mark role="img" aria-label={t(state)} weight={step.state === "todo" ? "regular" : "fill"} className={cn("shrink-0", color, roomy ? "h-[22px] w-[22px]" : "h-4 w-4")} />
            <span className="flex min-w-0 flex-1 flex-col">
              <span className={cn("font-medium text-fg [overflow-wrap:anywhere]", roomy ? "text-[15px]" : "text-xs")}>{step.label}</span>
              {step.note && <span className={cn("font-normal text-fg-muted [overflow-wrap:anywhere]", roomy ? "text-sm" : "text-[11px] leading-relaxed")}>{step.note}</span>}
            </span>
          </>
        );
        const box = cn("flex w-full items-start gap-2.5 text-left", roomy ? "min-h-11 px-1 py-2" : "px-1.5 py-1.5");
        return (
          <li key={n}>
            {task !== undefined && hasTask(task) ? (
              <Button type="button" variant="ghost" onClick={() => onTask(task)} className={cn("h-auto justify-start whitespace-normal", box)}>
                {row}
                <CaretRight className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-subtle" />
              </Button>
            ) : (
              <div className={box}>{row}</div>
            )}
          </li>
        );
      })}
    </ol>
  );
}

function BarsBlock({ block, className }: { block: Extract<CardBlock, { kind: "bars" }>; className: string }) {
  const max = block.max || 1;
  return (
    <div className={cn("flex flex-col gap-2.5", className)}>
      {block.items.map((bar, n) => (
        <div key={n} className="flex flex-col gap-1.5">
          <div className="flex items-baseline justify-between gap-3">
            <span className="min-w-0 text-fg [overflow-wrap:anywhere]">{bar.label}</span>
            <span className="shrink-0 tabular-nums text-fg-muted">{bar.value.toLocaleString()}{block.unit}</span>
          </div>
          <Progress value={(bar.value / max) * 100} aria-label={bar.label} />
        </div>
      ))}
    </div>
  );
}

/** A card that cannot be drawn is still there in words. */
class Guard extends Component<{ instead: ReactNode; children: ReactNode }, { broken: boolean }> {
  state = { broken: false };
  static getDerivedStateFromError() {
    return { broken: true };
  }
  render() {
    return this.state.broken ? this.props.instead : this.props.children;
  }
}
