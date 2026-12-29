import { useMemo, useState } from "react";
import {
  ArrowLeft,
  ArrowSquareOut,
  ChatCircle,
  GitBranch,
  HandPalm,
  MagnifyingGlassMinus,
  MagnifyingGlassPlus,
  Plus,
} from "@phosphor-icons/react";
import type {
  ChatStateResponse,
  DagNode,
  InboxItem,
  UserSettings,
  ViewsSnapshot,
} from "@/lib/types";
import { EMPTY_BUSY_KEYS } from "@/lib/busy";
import { translateState, useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import { stripMarkdown } from "@/lib/markdown";
import { getAttemptMergeReadiness } from "@/lib/mergeReadiness";
import {
  buildThreadSummaries,
  getAttemptMeta,
  getHiddenWorkItemSet,
  getOpenAttentionByWorkItem,
  getPrimaryAttemptId,
  normalizeLifecycleState,
  resolveEffectiveWorkItemState,
} from "@/lib/selectors";
import {
  attemptElapsedMs,
  attemptNowLine,
  computeLayers,
  curvePath,
  flowTone,
  isAttemptActive,
  isFailedState,
  isSatisfiedState,
  TONE_DOT,
  trustLabel,
} from "@/lib/taskFlow";
import { collectTaskIntents, type TaskIntent } from "@/lib/taskIntents";
import { cn, formatElapsed } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { MessageAvatar } from "./MessageAvatar";
import { stripAttachmentMarkers } from "./RichUserMessage";
import { TaskLineageView } from "./TaskLineageView";
import { TomoLogo } from "./TomoLogo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tip } from "@/components/ui/tooltip";

const INTENT_W = 264;
const INTENT_H = 156;
const NODE_W = 312;
const NODE_H = 108;
const PANEL_W = 320;
const PANEL_HEAD_H = 64;
const PANEL_ROW_H = 92;
const COL_GAP = 84;
const ROW_GAP = 24;
const PAD = 32;

type EdgeKind = "origin" | "goal" | "ok" | "waiting" | "blocked";

const EDGE_STYLES: Record<
  EdgeKind,
  { color: string; dash?: string; width: number; marker: string }
> = {
  origin: {
    color: "text-fg-subtle/60",
    dash: "3 4",
    width: 1,
    marker: "muted",
  },
  goal: { color: "text-fg-subtle/45", width: 1.5, marker: "muted" },
  ok: { color: "text-status-ok/70", width: 1.5, marker: "ok" },
  waiting: {
    color: "text-status-warn/80",
    dash: "5 4",
    width: 1.5,
    marker: "warn",
  },
  blocked: {
    color: "text-status-danger/85",
    dash: "5 4",
    width: 1.5,
    marker: "blocked",
  },
};

const ARROW_COLORS = {
  muted: "text-fg-subtle/60",
  ok: "text-status-ok/80",
  warn: "text-status-warn/90",
  blocked: "text-status-danger/90",
} as const;

interface FlowNode {
  id: number;
  node: DagNode;
  state: string;
  attention: InboxItem | undefined;
  needsHuman: boolean;
  /** The task waits only because an answer was delivered; nothing needs a decision. */
  isResult: boolean;
  /** The attempt the card talks about: the one that waits, else the winner or the latest. */
  focusAttemptId: number | null;
  x: number;
  y: number;
}

interface IntentCard {
  key: string;
  /** Null for the card that lists tasks created without a chat message. */
  intent: TaskIntent | null;
  rootIds: number[];
  x: number;
  y: number;
}

interface FlowEdge {
  key: string;
  d: string;
  kind: EdgeKind;
  taskIds: number[];
}

type OutcomeStatus = "merged" | "review" | "active" | "stopped";

function outcomeStatus(n: FlowNode): OutcomeStatus {
  if (isSatisfiedState(n.state)) return "merged";
  if (isFailedState(n.state)) return "stopped";
  return n.needsHuman ? "review" : "active";
}

function buildLayout(
  views: ViewsSnapshot | null,
  chatState: ChatStateResponse | null,
  focusWorkItemId?: number | null,
) {
  const hidden = getHiddenWorkItemSet(views);
  const allNodes = Object.values(views?.dag.nodes ?? {})
    .filter((n) => !hidden.has(n.work_item_id))
    .sort((a, b) => a.work_item_id - b.work_item_id);
  let raw = allNodes;
  if (focusWorkItemId !== null && focusWorkItemId !== undefined) {
    const allById = new Map(allNodes.map((n) => [n.work_item_id, n]));
    const target = allById.get(focusWorkItemId);
    if (!target) return null;
    const keepIds = new Set<number>([focusWorkItemId]);
    for (const depId of target.dependencies) {
      if (allById.has(depId)) keepIds.add(depId);
    }
    for (const candidate of allNodes) {
      if (candidate.dependencies.includes(focusWorkItemId)) {
        keepIds.add(candidate.work_item_id);
      }
    }
    raw = allNodes.filter((n) => keepIds.has(n.work_item_id));
  }
  if (raw.length === 0) return null;

  const attention = getOpenAttentionByWorkItem(views);
  const attentionKinds = new Map(
    buildThreadSummaries(views).map((th) => [th.workItemId, th.attentionKind]),
  );
  const rawById = new Map(raw.map((n) => [n.work_item_id, n]));
  const depsOf = (id: number) =>
    (rawById.get(id)?.dependencies ?? []).filter((d) => rawById.has(d));
  const layerOf = computeLayers(
    raw.map((n) => n.work_item_id),
    depsOf,
  );
  const layers: DagNode[][] = Array.from(
    { length: Math.max(...layerOf.values()) + 1 },
    () => [],
  );
  for (const n of raw) layers[layerOf.get(n.work_item_id) ?? 0].push(n);

  // Order each layer by average parent row (barycenter) to minimize crossings.
  const rowOf = new Map<number, number>();
  for (const layer of layers) {
    const score = (n: DagNode) => {
      const rows = depsOf(n.work_item_id).map((d) => rowOf.get(d) ?? 0);
      return rows.length === 0
        ? n.work_item_id
        : rows.reduce((sum, r) => sum + r, 0) / rows.length;
    };
    layer.sort(
      (a, b) => score(a) - score(b) || a.work_item_id - b.work_item_id,
    );
    layer.forEach((n, idx) => rowOf.set(n.work_item_id, idx));
  }

  const hasDependents = new Set(raw.flatMap((n) => depsOf(n.work_item_id)));
  const roots = raw.filter((n) => depsOf(n.work_item_id).length === 0);

  const intents = collectTaskIntents(chatState)
    .map((intent) => {
      const ids = intent.workItemIds.filter((id) => rawById.has(id));
      return {
        intent: intent as TaskIntent | null,
        key: intent.key,
        // Connect only where the request enters the flow, not every task it created.
        rootIds: ids.filter((id) => !depsOf(id).some((d) => ids.includes(d))),
      };
    })
    .filter((c) => c.rootIds.length > 0);
  const linked = new Set(intents.flatMap((c) => c.rootIds));
  const unlinkedRoots = roots
    .map((n) => n.work_item_id)
    .filter((id) => !linked.has(id));
  if (unlinkedRoots.length > 0) {
    intents.push({ intent: null, key: "direct", rootIds: unlinkedRoots });
  }

  const stackHeight = (count: number, h: number) =>
    count * h + Math.max(0, count - 1) * ROW_GAP;
  const leafCount = raw.length - hasDependents.size;
  const panelH = PANEL_HEAD_H + leafCount * PANEL_ROW_H;
  const contentH = Math.max(
    stackHeight(intents.length, INTENT_H),
    panelH,
    ...layers.map((l) => stackHeight(l.length, NODE_H)),
  );
  const height = contentH + PAD * 2;
  const top = (h: number) => (height - h) / 2;

  const firstX = PAD + INTENT_W + COL_GAP;
  const panelX = firstX + layers.length * (NODE_W + COL_GAP);
  const nodes: FlowNode[] = [];
  const nodeById = new Map<number, FlowNode>();
  layers.forEach((layer, l) => {
    const startY = top(stackHeight(layer.length, NODE_H));
    layer.forEach((node, idx) => {
      const id = node.work_item_id;
      const state = resolveEffectiveWorkItemState(views, id, node.state);
      const item = attention.get(id)?.[0];
      const waiting = node.attempts.find(
        (a) => normalizeLifecycleState(a.state) === "waitinghuman",
      )?.attempt_id;
      const waitsForHuman = normalizeLifecycleState(state) === "waitinghuman";
      const pureResult = attentionKinds.get(id) === "result";
      const n: FlowNode = {
        id,
        node,
        state,
        attention: item,
        needsHuman:
          !pureResult && (Boolean(item?.attention.blocking) || waitsForHuman),
        isResult: pureResult && waitsForHuman,
        focusAttemptId: isSatisfiedState(state)
          ? getPrimaryAttemptId(views, id)
          : (item?.attention.attempt_id ??
            waiting ??
            getPrimaryAttemptId(views, id)),
        x: firstX + l * (NODE_W + COL_GAP),
        y: startY + idx * (NODE_H + ROW_GAP),
      };
      nodes.push(n);
      nodeById.set(id, n);
    });
  });

  const meanY = (ids: number[]) =>
    ids.reduce((sum, id) => sum + (nodeById.get(id)?.y ?? 0), 0) / ids.length;
  const intentTop = top(stackHeight(intents.length, INTENT_H));
  const intentCards: IntentCard[] = intents
    .sort((a, b) => meanY(a.rootIds) - meanY(b.rootIds))
    .map((c, idx) => ({
      ...c,
      x: PAD,
      y: intentTop + idx * (INTENT_H + ROW_GAP),
    }));

  const outcomes = nodes
    .filter((n) => !hasDependents.has(n.id))
    .sort((a, b) => a.y - b.y || a.x - b.x);
  const panelY = top(panelH);

  const edges: FlowEdge[] = [];
  for (const card of intentCards) {
    for (const id of card.rootIds) {
      const n = nodeById.get(id)!;
      edges.push({
        key: `${card.key}->${id}`,
        d: curvePath(
          card.x + INTENT_W,
          card.y + INTENT_H / 2,
          n.x,
          n.y + NODE_H / 2,
        ),
        kind: "origin",
        taskIds: [id],
      });
    }
  }
  for (const n of nodes) {
    for (const depId of depsOf(n.id)) {
      const dep = nodeById.get(depId)!;
      edges.push({
        key: `${depId}->${n.id}`,
        d: curvePath(
          dep.x + NODE_W,
          dep.y + NODE_H / 2,
          n.x,
          n.y + NODE_H / 2,
        ),
        kind: isSatisfiedState(dep.state)
          ? "ok"
          : isFailedState(dep.state)
            ? "blocked"
            : "waiting",
        taskIds: [depId, n.id],
      });
    }
  }
  outcomes.forEach((n, idx) => {
    edges.push({
      key: `${n.id}->outcome`,
      d: curvePath(
        n.x + NODE_W,
        n.y + NODE_H / 2,
        panelX,
        panelY + PANEL_HEAD_H + (idx + 0.5) * PANEL_ROW_H,
      ),
      kind: "goal",
      taskIds: [n.id],
    });
  });

  return {
    nodes,
    nodeById,
    intentCards,
    outcomes,
    edges,
    panel: { x: panelX, y: panelY, height: panelH },
    width: panelX + PANEL_W + PAD,
    height,
  };
}

export interface DagViewProps {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  chatState?: ChatStateResponse | null;
  hasToken?: boolean;
  busyKeys?: ReadonlySet<string>;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
  onSelectThread: (workItemId: number) => void;
  onAddDependentTask: (parentWorkItemId: number) => void;
  onJumpToChat?: (channelId: string) => void;
  onApprove?: (item: InboxItem) => void;
  onOpenVerifyMerge?: (attemptId: number) => void;
  onAdoptDecision?: (attemptId: number) => void | Promise<void>;
  focusWorkItemId?: number | null;
  onExitFocus?: () => void;
}

export function DagView({
  views,
  settings = null,
  chatState = null,
  hasToken = false,
  busyKeys,
  onOpenAttempt,
  onSelectThread,
  onAddDependentTask,
  onJumpToChat,
  onApprove,
  onOpenVerifyMerge,
  onAdoptDecision,
  focusWorkItemId = null,
  onExitFocus,
}: DagViewProps) {
  const { t } = useI18n();
  const [zoom, setZoom] = useState(1);
  const [hoveredId, setHoveredId] = useState<number | null>(null);
  const [selectedDrillWorkItemId, setSelectedDrillWorkItemId] = useState<
    number | null
  >(null);
  const layout = useMemo(
    () => buildLayout(views, chatState, focusWorkItemId),
    [views, chatState, focusWorkItemId],
  );
  const isFocusMode = focusWorkItemId !== null && focusWorkItemId !== undefined;
  const focusedNode =
    isFocusMode ? layout?.nodeById.get(focusWorkItemId) : undefined;

  const drillNode =
    selectedDrillWorkItemId !== null
      ? layout?.nodeById.get(selectedDrillWorkItemId)
      : undefined;
  if (drillNode && drillNode.node.attempts.length >= 2) {
    return (
      <TaskLineageView
        key={drillNode.id}
        views={views}
        settings={settings}
        node={drillNode.node}
        defaultAttemptId={drillNode.focusAttemptId}
        hasToken={hasToken}
        busyKeys={busyKeys ?? EMPTY_BUSY_KEYS}
        onBack={() => setSelectedDrillWorkItemId(null)}
        onOpenAttempt={onOpenAttempt}
        onSelectThread={onSelectThread}
        onApprove={onApprove}
        onOpenVerifyMerge={onOpenVerifyMerge}
        onAdoptDecision={onAdoptDecision}
      />
    );
  }

  const nodeById = layout?.nodeById;
  const isHighlighted = (ids: number[]) => {
    if (hoveredId === null || ids.includes(hoveredId)) return true;
    const hoveredDeps = nodeById?.get(hoveredId)?.node.dependencies ?? [];
    return ids.some(
      (id) =>
        hoveredDeps.includes(id) ||
        nodeById?.get(id)?.node.dependencies.includes(hoveredId),
    );
  };

  const openFocus = (n: FlowNode) => {
    if (n.focusAttemptId !== null) onOpenAttempt(n.id, n.focusAttemptId);
    else onSelectThread(n.id);
  };
  const review = (n: FlowNode) => {
    const aid = n.focusAttemptId;
    if (
      aid !== null &&
      hasToken &&
      onOpenVerifyMerge &&
      getAttemptMergeReadiness(views, aid).canVerifyMerge
    ) {
      onOpenVerifyMerge(aid);
    } else {
      openFocus(n);
    }
  };

  const nowLine = (n: FlowNode): string => {
    const running = n.node.attempts.find((a) =>
      isAttemptActive(views, a.attempt_id, a.state),
    );
    const aid = n.needsHuman
      ? n.focusAttemptId
      : (running?.attempt_id ?? n.focusAttemptId);
    const blockers = n.node.dependencies.filter((d) => {
      const dep = nodeById?.get(d);
      return dep && !isSatisfiedState(dep.state);
    });
    if (blockers.length > 0 && !n.needsHuman && !running) {
      return t("dag.blockedBy", {
        ids: blockers.map((id) => `#${id}`).join(", "),
      });
    }
    if (aid === null) return t("dag.noAttempts");
    const state = isSatisfiedState(n.state)
      ? n.state
      : (n.node.attempts.find((a) => a.attempt_id === aid)?.state ?? n.state);
    return attemptNowLine(t, views, aid, state, n.attention);
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          {isFocusMode && onExitFocus && (
            <Button
              variant="ghost"
              size="sm"
              className="-ml-2 mb-0.5 h-7 self-start gap-1.5 px-2 text-xs text-fg-muted hover:text-fg"
              onClick={onExitFocus}
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              {t("dag.title")}
            </Button>
          )}
          <h1 className="text-base font-semibold text-fg">
            {focusedNode
              ? `#${focusedNode.id} ${focusedNode.node.title}`
              : t("dag.title")}
          </h1>
          <p className="text-xs text-fg-muted">{t("dag.subtitle")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-3">
          {focusedNode && focusedNode.node.attempts.length >= 2 && (
            <Button
              variant="outline"
              size="sm"
              className="h-7 gap-1.5 px-2.5 text-xs"
              onClick={() => {
                setHoveredId(null);
                setSelectedDrillWorkItemId(focusedNode.id);
              }}
            >
              <GitBranch className="h-3.5 w-3.5" />
              {t("dag.attemptsCount", { n: focusedNode.node.attempts.length })}
            </Button>
          )}
          <div className="hidden flex-wrap items-center gap-3 text-[11px] text-fg-muted sm:flex">
            <span className="inline-flex items-center gap-1.5">
              <span className="h-0.5 w-4 rounded-full bg-status-ok/80" />
              {t("dag.legendSatisfied")}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span className="h-0 w-4 border-t-2 border-dashed border-status-warn/80" />
              {t("dag.legendWaiting")}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span className="h-0 w-4 border-t-2 border-dashed border-status-danger/85" />
              {t("dag.legendBlocked")}
            </span>
          </div>

          {layout && (
            <div className="inline-flex items-center gap-1 rounded-md border border-border bg-bg-surface p-0.5">
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("dag.zoomOut")}
                onClick={() =>
                  setZoom((z) => Math.max(0.6, +(z - 0.1).toFixed(2)))
                }
              >
                <MagnifyingGlassMinus className="h-3.5 w-3.5" />
              </Button>
              <Button
                variant="ghost"
                size="sm"
                className="px-2 font-mono tabular-nums"
                title={t("dag.zoomReset")}
                onClick={() => setZoom(1)}
              >
                {Math.round(zoom * 100)}%
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t("dag.zoomIn")}
                onClick={() =>
                  setZoom((z) => Math.min(1.4, +(z + 0.1).toFixed(2)))
                }
              >
                <MagnifyingGlassPlus className="h-3.5 w-3.5" />
              </Button>
            </div>
          )}
        </div>
      </div>

      {!layout ? (
        <Card>
          <CardContent className="p-8 text-center text-xs text-fg-subtle">
            {t("dag.empty")}
          </CardContent>
        </Card>
      ) : (
        <Card className="flex min-h-0 flex-1 flex-col overflow-hidden bg-bg-surface/40">
          <ScrollArea horizontal className="min-h-0 flex-1">
            <div
              className="relative"
              style={{
                width: Math.ceil(layout.width * zoom),
                height: Math.ceil(layout.height * zoom),
              }}
            >
              <div
                className="relative origin-top-left"
                style={{
                  width: layout.width,
                  height: layout.height,
                  transform: `scale(${zoom})`,
                }}
              >
                <svg
                  className="pointer-events-none absolute inset-0 overflow-visible"
                  width={layout.width}
                  height={layout.height}
                  aria-hidden="true"
                >
                  <defs>
                    {Object.entries(ARROW_COLORS).map(([name, color]) => (
                      <marker
                        key={name}
                        id={`flow-arrow-${name}`}
                        viewBox="0 0 8 8"
                        refX="7"
                        refY="4"
                        markerWidth="6"
                        markerHeight="6"
                        orient="auto"
                      >
                        <path
                          d="M 0 1 L 7 4 L 0 7 z"
                          fill="currentColor"
                          className={color}
                        />
                      </marker>
                    ))}
                  </defs>
                  {layout.edges.map((edge) => {
                    const style = EDGE_STYLES[edge.kind];
                    const active =
                      hoveredId === null || edge.taskIds.includes(hoveredId);
                    return (
                      <path
                        key={edge.key}
                        d={edge.d}
                        fill="none"
                        stroke="currentColor"
                        strokeWidth={style.width}
                        strokeDasharray={style.dash}
                        markerEnd={`url(#flow-arrow-${style.marker})`}
                        className={cn(
                          style.color,
                          "transition-opacity duration-150",
                          active ? "opacity-100" : "opacity-20",
                        )}
                      />
                    );
                  })}
                </svg>

                {layout.intentCards.map((card) => (
                  <IntentCardView
                    key={card.key}
                    card={card}
                    views={views}
                    settings={settings}
                    dimmed={!isHighlighted(card.rootIds)}
                    onJumpToChat={onJumpToChat}
                    onSelectThread={onSelectThread}
                  />
                ))}

                {layout.nodes.map((n) => {
                  const attempts = n.node.attempts;
                  const trust = trustLabel(
                    t,
                    views?.diffs.work_items[String(n.id)]?.trust,
                  );
                  const tone = flowTone(n.state, n.needsHuman, n.isResult);
                  const stateLabel = n.isResult
                    ? t("inbox.resultReady")
                    : translateState(t, n.state);
                  const elapsed = Math.max(
                    0,
                    ...attempts.map((a) =>
                      attemptElapsedMs(views, a.attempt_id),
                    ),
                  );
                  const turns = attempts.reduce(
                    (sum, a) =>
                      sum + (getAttemptMeta(views, a.attempt_id)?.turns_used ?? 0),
                    0,
                  );
                  return (
                    <Card
                      key={n.id}
                      onMouseEnter={() => setHoveredId(n.id)}
                      onMouseLeave={() => setHoveredId(null)}
                      className={cn(
                        "absolute overflow-hidden bg-bg-elevated transition-opacity duration-150",
                        n.needsHuman
                          ? "border-accent ring-1 ring-accent/40"
                          : isFocusMode &&
                            n.id === focusWorkItemId &&
                            "border-border-strong ring-1 ring-border-strong/60",
                        !isHighlighted([n.id]) && "opacity-35",
                      )}
                      style={{
                        left: n.x,
                        top: n.y,
                        width: NODE_W,
                        height: NODE_H,
                      }}
                    >
                      <CardContent className="flex h-full flex-col justify-between gap-1.5 p-3">
                        <div className="flex items-center gap-2">
                          <span
                            role="img"
                            aria-label={stateLabel}
                            title={stateLabel}
                            className={cn(
                              "h-2 w-2 shrink-0 rounded-full",
                              TONE_DOT[tone],
                            )}
                          />
                          <Button
                            variant="ghost"
                            onClick={() => onSelectThread(n.id)}
                            title={n.node.title}
                            className="h-auto min-w-0 flex-1 justify-start p-0 text-left hover:bg-transparent"
                          >
                            <span className="truncate text-xs font-semibold text-fg hover:text-accent">
                              {n.node.title}
                            </span>
                          </Button>
                          {trust && <Badge>{trust}</Badge>}
                        </div>

                        <p
                          className={cn(
                            "truncate text-[11px]",
                            n.needsHuman ? "text-fg" : "text-fg-muted",
                          )}
                          title={nowLine(n)}
                        >
                          {nowLine(n)}
                        </p>

                        <div className="flex items-center gap-2">
                          <div className="flex shrink-0 items-center gap-0.5">
                            {attempts.slice(-3).map((a) => {
                              const bot = resolveBotForAttempt(
                                views,
                                settings,
                                a.attempt_id,
                              );
                              const label = `${bot.name} #${a.attempt_id}: ${translateState(t, a.state)}`;
                              return (
                                <Tip key={a.attempt_id} label={label}>
                                  <Button
                                    variant="ghost"
                                    aria-label={label}
                                    onClick={() =>
                                      onOpenAttempt(n.id, a.attempt_id)
                                    }
                                    className="h-6 w-6 p-0"
                                  >
                                    <BotAvatar avatar={bot.avatar} size={18} />
                                  </Button>
                                </Tip>
                              );
                            })}
                          </div>
                          <span className="min-w-0 flex-1 truncate font-mono text-[10px] text-fg-subtle tabular-nums">
                            {elapsed > 0 && formatElapsed(elapsed)}
                            {elapsed > 0 && turns > 0 && " · "}
                            {turns > 0 && t("dag.turns", { n: turns })}
                          </span>
                          {attempts.length >= 2 && (
                            <Button
                              variant="ghost"
                              size="sm"
                              className="h-6 gap-1 px-1.5 text-[10px]"
                              onClick={() => {
                                setHoveredId(null);
                                setSelectedDrillWorkItemId(n.id);
                              }}
                            >
                              <GitBranch className="h-3 w-3" />
                              {t("dag.attemptsCount", { n: attempts.length })}
                            </Button>
                          )}
                          {n.needsHuman ? (
                            <Button
                              variant="default"
                              size="sm"
                              className="h-6 px-2 text-[10px]"
                              onClick={() => openFocus(n)}
                            >
                              {t("timeline.handle")}
                            </Button>
                          ) : (
                            <Tip label={t("dag.dependentTask")}>
                              <Button
                                variant="ghost"
                                aria-label={t("dag.dependentTask")}
                                className="h-6 w-6 p-0"
                                onClick={() => onAddDependentTask(n.id)}
                              >
                                <Plus className="h-3 w-3" />
                              </Button>
                            </Tip>
                          )}
                        </div>
                      </CardContent>
                    </Card>
                  );
                })}

                <OutcomesPanel
                  views={views}
                  outcomes={layout.outcomes}
                  panel={layout.panel}
                  nowLine={nowLine}
                  hoveredId={hoveredId}
                  onHover={setHoveredId}
                  onOpen={openFocus}
                  onReview={review}
                />
              </div>
            </div>
          </ScrollArea>
        </Card>
      )}
    </div>
  );
}

function IntentCardView({
  card,
  views,
  settings,
  dimmed,
  onJumpToChat,
  onSelectThread,
}: {
  card: IntentCard;
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  dimmed: boolean;
  onJumpToChat?: (channelId: string) => void;
  onSelectThread: (workItemId: number) => void;
}) {
  const { t } = useI18n();
  const { intent } = card;
  const author = intent?.source ?? intent?.reply;
  const firstRoot = card.rootIds[0];

  const rootPrompt = (id: number): string => {
    const node = views?.dag.nodes[String(id)];
    const first = node?.attempts[0]?.attempt_id;
    const prompt =
      typeof first === "number" ? getAttemptMeta(views, first)?.prompt : "";
    return (
      stripMarkdown(stripAttachmentMarkers(prompt ?? "")) || node?.title || ""
    );
  };

  return (
    <Card
      className={cn(
        "absolute overflow-hidden bg-bg-elevated transition-opacity duration-150",
        dimmed && "opacity-35",
      )}
      style={{ left: card.x, top: card.y, width: INTENT_W, height: INTENT_H }}
    >
      <Button
        variant="ghost"
        onClick={() =>
          intent && onJumpToChat
            ? onJumpToChat(intent.channelId)
            : onSelectThread(firstRoot)
        }
        title={intent ? t("dag.jumpToChat") : t("inbox.openThread")}
        className="flex h-full w-full flex-col items-stretch justify-start gap-1.5 whitespace-normal rounded-lg p-3 text-left font-normal"
      >
        <span className="flex items-center gap-2">
          {author ? (
            <MessageAvatar message={author} settings={settings} size={20} />
          ) : (
            <TomoLogo size={20} />
          )}
          <span className="min-w-0 flex-1 truncate text-[11px] font-semibold text-fg">
            {intent ? t("dag.intentLabel") : t("dag.intentFallback")}
          </span>
          {intent ? (
            <ChatCircle className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
          ) : (
            <ArrowSquareOut className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
          )}
        </span>
        {intent ? (
          <>
            <span className="line-clamp-3 break-words text-xs leading-snug text-fg">
              {intent.source
                ? stripMarkdown(stripAttachmentMarkers(intent.source.content))
                : rootPrompt(firstRoot)}
            </span>
            {intent.understanding && (
              <span className="line-clamp-2 break-words border-l-2 border-border-strong pl-2 text-[11px] leading-snug text-fg-muted">
                {t("dag.intentUnderstanding", {
                  text: stripMarkdown(intent.understanding),
                })}
              </span>
            )}
          </>
        ) : (
          card.rootIds.slice(0, 3).map((id) => (
            <span
              key={id}
              className={cn(
                "break-words text-[11px] leading-snug text-fg-muted",
                card.rootIds.length === 1 ? "line-clamp-5" : "line-clamp-2",
              )}
            >
              <span className="font-mono text-fg-subtle">#{id}</span>{" "}
              {rootPrompt(id)}
            </span>
          ))
        )}
      </Button>
    </Card>
  );
}

function OutcomesPanel({
  views,
  outcomes,
  panel,
  nowLine,
  hoveredId,
  onHover,
  onOpen,
  onReview,
}: {
  views: ViewsSnapshot | null;
  outcomes: FlowNode[];
  panel: { x: number; y: number; height: number };
  nowLine: (n: FlowNode) => string;
  hoveredId: number | null;
  onHover: (id: number | null) => void;
  onOpen: (n: FlowNode) => void;
  onReview: (n: FlowNode) => void;
}) {
  const { t } = useI18n();
  const count = (status: OutcomeStatus) =>
    outcomes.filter((n) => outcomeStatus(n) === status).length;
  const stopped = count("stopped");

  return (
    <Card
      className="absolute overflow-hidden bg-bg-elevated"
      style={{
        left: panel.x,
        top: panel.y,
        width: PANEL_W,
        height: panel.height,
      }}
    >
      <div
        className="flex flex-col justify-center gap-0.5 px-3"
        style={{ height: PANEL_HEAD_H }}
      >
        <span className="text-xs font-semibold text-fg">
          {t("dag.outcomes")}
        </span>
        <span className="line-clamp-2 text-[11px] leading-snug text-fg-muted">
          {t("dag.outcomesSummary", {
            total: outcomes.length,
            merged: count("merged"),
            review: count("review"),
            active: count("active"),
          })}
          {stopped > 0 && ` · ${t("dag.outcomesStopped", { n: stopped })}`}
        </span>
      </div>
      {outcomes.map((n) => {
        const files =
          n.focusAttemptId !== null
            ? (views?.diffs.attempts[String(n.focusAttemptId)]?.changed_paths
                .length ?? 0)
            : 0;
        const trust = trustLabel(
          t,
          views?.diffs.work_items[String(n.id)]?.trust,
        );
        return (
          <div
            key={n.id}
            onMouseEnter={() => onHover(n.id)}
            onMouseLeave={() => onHover(null)}
            className={cn(
              "flex flex-col justify-center gap-1.5 border-t border-border px-3 transition-colors",
              hoveredId === n.id && "bg-bg-hover/50",
            )}
            style={{ height: PANEL_ROW_H }}
          >
            <div className="flex items-center gap-2">
              <Badge variant={flowTone(n.state, n.needsHuman, n.isResult)}>
                {n.isResult
                  ? t("inbox.resultReady")
                  : translateState(t, n.state)}
              </Badge>
              <Button
                variant="ghost"
                onClick={() => onOpen(n)}
                title={n.node.title}
                className="h-auto min-w-0 flex-1 justify-start p-0 text-left hover:bg-transparent"
              >
                <span className="truncate text-xs font-medium text-fg hover:text-accent">
                  {n.node.title}
                </span>
              </Button>
            </div>
            <p className="truncate text-[11px] text-fg-muted">{nowLine(n)}</p>
            <div className="flex h-6 items-center gap-2 text-[10px] text-fg-subtle">
              <span className="min-w-0 flex-1 truncate">
                {[
                  files > 0 && t("inbox.filesChanged", { count: files }),
                  trust,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
              {n.needsHuman && (
                <Button
                  variant="default"
                  size="sm"
                  className="h-6 gap-1 px-2 text-[10px]"
                  onClick={() => onReview(n)}
                >
                  <HandPalm className="h-3 w-3" />
                  {t("dag.goReview")}
                </Button>
              )}
            </div>
          </div>
        );
      })}
    </Card>
  );
}
