import { toast } from "@/components/ui/sonner";
import { Avatar, AvatarImage } from "@/components/ui/avatar";
import { useState, useRef } from "react";
import {
  ArrowUp,
  Bell,
  CalendarDots,
  CaretDown,
  ChatCircleDots,
  DotsThree,
  ListChecks,
  Plus,
  PuzzlePiece,
  Upload,
} from "@phosphor-icons/react";
import { BotAvatar } from "@/components/BotAvatar";
import { MessageContent, MessageDivider } from "@/components/ai/message";
import {
  PromptInput,
  PromptInputTextarea,
  PromptInputToolbar,
} from "@/components/ai/prompt-input";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuTrigger,
  DropdownMenuContent,
  DropdownMenuItem,
} from "@/components/ui/dropdown-menu";
import {
  Sidebar,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "@/components/ui/sidebar";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";
import { BOT_AVATAR_OPTIONS } from "@/lib/bots";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { readScreenshot, type Pair } from "./ImportDialog";

export const examples = [
  ["prompt", "ChatView", "review.prompt", "review.promptWhy"],
  ["messages", "ChatView", "review.messages", "review.messagesWhy"],
  ["rail", "IconRail", "review.rail", "review.railWhy"],
  ["avatars", "BotAvatar", "review.avatars", "review.avatarsWhy"],
  ["activity", "InboxView", "review.activity", "review.activityWhy"],
] as const;
export type Suggestion = {
  id: string;
  title: string;
  path: string;
  reason: string;
  pair?: Pair;
};

function RailSample({ after }: { after: boolean }) {
  const { t } = useI18n();
  const [active, setActive] = useState(0);
  const [schedule, setSchedule] = useState(true);
  const items = [
    [ChatCircleDots, t("chat.navTab")],
    [Bell, t("inbox.activityTitle")],
    [ListChecks, t("rail.tasks")],
    [CalendarDots, t("rail.schedule")],
    [PuzzlePiece, t("rail.plugins")],
  ] as const;
  return (
    <div className="flex w-full items-center justify-center gap-3">
      {after ? (
        <Sidebar collapsible="icon" className="h-auto rounded-xl border py-2">
          <SidebarMenu>
            {items.map(([Icon, label], i) =>
              i === 3 && !schedule ? null : (
                <SidebarMenuItem key={i}>
                  <Tip side="right" label={label}>
                    <SidebarMenuButton
                      aria-label={label}
                      isActive={active === i}
                      onClick={() => setActive(i)}
                    >
                      <Icon size={18} />
                    </SidebarMenuButton>
                  </Tip>
                </SidebarMenuItem>
              ),
            )}
            <SidebarMenuItem>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <SidebarMenuButton aria-label={t("rail.more")}>
                    <DotsThree size={20} />
                  </SidebarMenuButton>
                </DropdownMenuTrigger>
                <DropdownMenuContent side="right">
                  <DropdownMenuCheckboxItem
                    checked={schedule}
                    onCheckedChange={setSchedule}
                  >
                    {t("rail.schedule")}
                  </DropdownMenuCheckboxItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </SidebarMenuItem>
          </SidebarMenu>
        </Sidebar>
      ) : (
        <div className="flex flex-wrap justify-center gap-1">
          {items.map(([, label], i) => (
            <Button
              key={i}
              size="sm"
              variant={active === i ? "default" : "outline"}
              onClick={() => setActive(i)}
            >
              {label}
            </Button>
          ))}
        </div>
      )}
      {after && <span className="text-sm font-medium">{items[active][1]}</span>}
    </div>
  );
}

function InputSample({ after }: { after: boolean }) {
  const { t } = useI18n();
  const [draft, setDraft] = useState("");
  const [model, setModel] = useState("Claude");
  const [sent, setSent] = useState("");
  const send = () => {
    if (draft.trim()) {
      setSent(draft);
      setDraft("");
    }
  };
  const props = {
    value: draft,
    placeholder: t("composer.promptPlaceholder"),
    onChange: (e: React.ChangeEvent<HTMLTextAreaElement>) =>
      setDraft(e.target.value),
  };
  return (
    <div className="flex w-full flex-col gap-4">
      {sent && (
        <MessageContent
          from="user"
          className="line-clamp-2 self-end"
          text={sent}
        />
      )}
      {after ? (
        <PromptInput onSubmit={send} className="px-3">
          <PromptInputTextarea {...props} onSubmitShortcut={send} />
          <PromptInputToolbar>
            <Button
              type="button"
              variant="outline"
              size="icon"
              className="rounded-full"
              aria-label={t("chat.mentionButton")}
              onClick={() => setDraft((prev) => prev + " @小艺 ")}
            >
              <Plus size={15} />
            </Button>
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="outline" className="ml-auto rounded-full">
                  {model}
                  <CaretDown size={12} />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent>
                {["Claude", "Codex"].map((name) => (
                  <DropdownMenuItem key={name} onSelect={() => setModel(name)}>
                    {name}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
            <Button
              type="submit"
              variant="default"
              className="rounded-full"
              size="icon"
              aria-label={t("chat.send")}
              disabled={!draft.trim()}
            >
              <ArrowUp size={16} />
            </Button>
          </PromptInputToolbar>
        </PromptInput>
      ) : (
        <Card className="flex flex-col items-end gap-2 rounded p-3">
          <Textarea {...props} />
          <Button disabled={!draft.trim()} onClick={send}>
            {t("chat.send")}
          </Button>
        </Card>
      )}
    </div>
  );
}

export function Preview({ item, after }: { item: Suggestion; after: boolean }) {
  const { t } = useI18n();
  const fileInput = useRef<HTMLInputElement>(null);
  const [preview, setPreview] = useState("");
  const [picked, setPicked] = useState("avatar-ui");
  const [expanded, setExpanded] = useState(false);
  if (item.pair) {
    const file = after ? item.pair.after : item.pair.before;
    return (
      <img
        src={file.src}
        alt={file.name}
        draggable={false}
        className="absolute inset-0 h-full w-full object-contain"
      />
    );
  }
  const avatar = <BotAvatar avatar="avatar-ui" size={24} />;
  return (
    <div className="mx-auto flex w-full min-w-0 max-w-lg flex-col gap-4 px-4 py-10">
      {item.id === "prompt" && <InputSample after={after} />}
      {item.id === "messages" && (
        <>
          <MessageContent
            from="user"
            className={cn("self-end", !after && "rounded-md border")}
            text={t("ai.suggestComposer1")}
          />
          <MessageContent
            className={cn(!after && "rounded-md border bg-card p-3")}
          >
            <div className="mb-2 flex items-center gap-2 text-xs font-semibold">
              {avatar}小艺
            </div>
            {t("human.readyForMerge")}
          </MessageContent>
          {after && <MessageDivider>{t("review.checkpoint")}</MessageDivider>}
        </>
      )}
      {item.id === "rail" && <RailSample after={after} />}
      {item.id === "avatars" && (
        <>
          <div className="flex flex-wrap justify-center gap-2">
            {BOT_AVATAR_OPTIONS.map((opt) => (
              <Tip key={opt.id} label={t(opt.labelKey)}>
                <Button
                  variant="ghost"
                  className={cn(
                    "h-12 w-12 rounded-2xl p-1",
                    picked === opt.id && "ring-1 ring-foreground",
                  )}
                  aria-pressed={picked === opt.id}
                  aria-label={t(opt.labelKey)}
                  onClick={() => setPicked(opt.id)}
                >
                  {after ? (
                    <BotAvatar avatar={opt.id} size={40} />
                  ) : (
                    <span
                      className="h-7 w-7 rounded-full"
                      style={{ backgroundColor: opt.swatch }}
                    />
                  )}
                </Button>
              </Tip>
            ))}
          </div>
          {after && (
            <>
              {/* shadcn-file-input */}
              <input
                type="file"
                accept="image/png,image/jpeg"
                className="hidden"
                ref={fileInput}
                onChange={async (e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (!file) return;
                  try {
                    setPreview((await readScreenshot(file)).src);
                    setPicked("custom");
                  } catch {
                    toast.error(t("review.invalid"));
                  }
                }}
              />
              <Button
                variant="outline"
                className="self-center rounded-full"
                onClick={() => fileInput.current?.click()}
              >
                {picked === "custom" ? (
                  <Avatar className="h-6 w-6">
                    <AvatarImage src={preview} alt={t("bot.upload")} />
                  </Avatar>
                ) : (
                  <Upload size={14} />
                )}
                {t("bot.upload")}
              </Button>
            </>
          )}
        </>
      )}
      {item.id === "activity" &&
        (after ? (
          <Card className="space-y-3 rounded-2xl p-4">
            <div className="flex items-center gap-2 font-semibold">
              {avatar}小艺
              <span className="ml-auto text-xs font-normal text-muted-foreground">
                {t("time.minutesAgo", { n: 2 })}
              </span>
            </div>
            <p className="text-sm leading-relaxed">
              {t("human.needsDecision")}
            </p>
            <Button
              size="sm"
              aria-expanded={expanded}
              onClick={() => setExpanded(!expanded)}
            >
              {t("inbox.openConversation")}
            </Button>
            {expanded && <p>{t("human.attentionApproval")}</p>}
          </Card>
        ) : (
          <Card className="flex flex-wrap gap-2 p-4 font-mono">
            <Badge>WaitingHuman</Badge>
            <Badge>Approval</Badge>
            <Badge>#104</Badge>
          </Card>
        ))}
    </div>
  );
}
