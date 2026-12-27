import { ArrowRight, Plus } from "@phosphor-icons/react";
import type { UserSettings, ViewsSnapshot } from "@/lib/types";
import { translateState, useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import { stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";

export function DagView({
  views,
  settings = null,
  onOpenAttempt,
  onSelectThread,
  onAddDependentTask,
}: {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onSelectThread: (workItemId: number) => void;
  onAddDependentTask: (parentWorkItemId: number) => void;
}) {
  const { t } = useI18n();
  const nodes = views
    ? Object.values(views.dag.nodes).sort(
        (a, b) => a.work_item_id - b.work_item_id,
      )
    : [];

  const nodeById = new Map(nodes.map((n) => [n.work_item_id, n]));

  const primaryBotForNode = (workItemId: number) => {
    const node = nodeById.get(workItemId);
    const aid = node?.attempts[node.attempts.length - 1]?.attempt_id;
    if (typeof aid !== "number") return null;
    return resolveBotForAttempt(views, settings, aid);
  };

  return (
    <ScrollArea className="flex-1 bg-bg-base">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-5 p-6">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">{t("dag.title")}</h1>
          <p className="text-xs text-fg-muted">{t("dag.subtitle")}</p>
        </div>

        {nodes.length === 0 ? (
          <Card>
            <CardContent className="p-6 text-center text-xs text-fg-subtle">
              {t("dag.empty")}
            </CardContent>
          </Card>
        ) : (
          <div className="flex flex-col gap-3">
            {nodes.map((node) => {
              const nodeBot = primaryBotForNode(node.work_item_id);
              return (
                <Card key={node.work_item_id}>
                  <CardContent className="flex flex-col gap-3 p-4">
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <Button variant="ghost"
                        type="button"
                        onClick={() => onSelectThread(node.work_item_id)}
                        className="h-auto justify-start whitespace-normal p-0 group flex min-w-0 flex-col items-start gap-1 text-left"
                      >
                        <div className="flex flex-wrap items-center gap-2">
                          {nodeBot && (
                            <BotAvatar
                              avatar={nodeBot.avatar}
                              size={22}
                              label={nodeBot.name}
                            />
                          )}
                          <span className="font-mono text-[11px] text-fg-subtle">
                            #{node.work_item_id}
                          </span>
                          <span className="text-xs font-semibold text-fg transition-colors group-hover:text-accent">
                            {node.title}
                          </span>
                          <Badge variant={stateTone(node.state)}>
                            {translateState(t, node.state)}
                          </Badge>
                        </div>
                      </Button>

                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => onAddDependentTask(node.work_item_id)}
                      >
                        <Plus className="h-3.5 w-3.5" />
                        {t("dag.dependentTask")}
                      </Button>
                    </div>

                    {/* Dependencies with clear A -> B handoff chips */}
                    {node.dependencies.length > 0 && (
                      <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                        <span className="text-fg-subtle">
                          {t("dag.dependsOn")}
                        </span>
                        {node.dependencies.map((depId) => {
                          const depNode = nodeById.get(depId);
                          const depBot = primaryBotForNode(depId);
                          return (
                            <Button variant="ghost"
                              key={depId}
                              type="button"
                              onClick={() => onSelectThread(depId)}
                              className="h-auto justify-start whitespace-normal p-0 press-scale inline-flex items-center gap-1.5 rounded-full border border-border bg-bg-elevated px-2.5 py-0.5 text-[11px] text-fg-muted hover:border-border-strong hover:text-fg"
                            >
                              {depBot && (
                                <BotAvatar avatar={depBot.avatar} size={14} />
                              )}
                              <span className="font-mono text-[10px]">
                                #{depId}
                              </span>
                              <span className="max-w-[120px] truncate">
                                {depBot
                                  ? depBot.name
                                  : depNode?.title ?? ""}
                              </span>
                              <ArrowRight className="h-3 w-3 text-fg-subtle" />
                              {nodeBot && (
                                <span className="inline-flex items-center gap-1 text-fg">
                                  <BotAvatar
                                    avatar={nodeBot.avatar}
                                    size={14}
                                  />
                                  <span>{nodeBot.name}</span>
                                </span>
                              )}
                            </Button>
                          );
                        })}
                      </div>
                    )}

                    {/* Attempts */}
                    <div className="flex flex-wrap items-center gap-1.5">
                      {node.attempts.length === 0 ? (
                        <span className="text-[11px] text-fg-subtle">
                          {t("dag.noAttempts")}
                        </span>
                      ) : (
                        node.attempts.map((att) => {
                          const bot = resolveBotForAttempt(
                            views,
                            settings,
                            att.attempt_id,
                          );
                          return (
                            <Button variant="ghost"
                              key={att.attempt_id}
                              type="button"
                              onClick={() =>
                                onOpenAttempt(node.work_item_id, att.attempt_id)
                              }
                              className="h-auto justify-start whitespace-normal p-0 press-scale inline-flex items-center gap-1.5 rounded-md border border-border bg-bg-base px-2.5 py-1 text-[11px] hover:border-accent"
                            >
                              <BotAvatar avatar={bot.avatar} size={16} />
                              <span className="font-medium text-fg">
                                {bot.name}
                              </span>
                              <span className="font-mono text-[10px] text-fg-subtle">
                                #{att.attempt_id}
                              </span>
                              {typeof att.parent_attempt_id === "number" && (
                                <span className="font-mono text-[10px] text-fg-subtle">
                                  {t("dag.fromAttempt", {
                                    id: att.parent_attempt_id,
                                  })}
                                </span>
                              )}
                              <Badge variant={stateTone(att.state)}>
                                {translateState(t, att.state)}
                              </Badge>
                            </Button>
                          );
                        })
                      )}
                    </div>
                  </CardContent>
                </Card>
              );
            })}
          </div>
        )}
      </div>
    </ScrollArea>
  );
}
