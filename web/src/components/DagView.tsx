import { useMemo, useState } from "react";
import {
  FlagCheckered,
  MagnifyingGlassMinus,
  MagnifyingGlassPlus,
  Play,
  Plus,
  WarningCircle,
} from "@phosphor-icons/react";
import type { DagNode, UserSettings, ViewsSnapshot } from "@/lib/types";
import { translateState, useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import {
  getHiddenWorkItemSet,
  normalizeLifecycleState,
  resolveEffectiveWorkItemState,
} from "@/lib/selectors";
import { cn, stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";

const ANCHOR_W = 92;
const ANCHOR_H = 38;
const NODE_W = 276;
const NODE_H = 148;
const COL_GAP = 84;
const ROW_GAP = 24;
const PAD_X = 32;
const PAD_Y = 32;

function isSatisfiedState(state: string): boolean {
  const s = normalizeLifecycleState(state);
  return (
    s.includes("integrated") ||
    s.includes("succeeded") ||
    s.includes("completed") ||
    s.includes("done")
  );
}

function isFailedState(state: string): boolean {
  const s = normalizeLifecycleState(state);
  return (
    s.includes("fail") ||
    s.includes("cancel") ||
    s.includes("abort") ||
    s.includes("reject") ||
    s.includes("abandon")
  );
}

interface PositionedNode {
  node: DagNode;
  effectiveState: string;
  layer: number;
  x: number;
  y: number;
}

interface GraphEdge {
  key: string;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  kind: "start" | "goal" | "ok" | "waiting" | "blocked";
  fromId?: number;
  toId?: number;
}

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
  const [zoom, setZoom] = useState(1);
  const [hoveredId, setHoveredId] = useState<number | null>(null);

  const layout = useMemo(() => {
    const hidden = getHiddenWorkItemSet(views);
    const nodes = views
      ? Object.values(views.dag.nodes)
          .filter((n) => !hidden.has(n.work_item_id))
          .sort((a, b) => a.work_item_id - b.work_item_id)
      : [];

    if (nodes.length === 0) {
      return {
        positioned: [] as PositionedNode[],
        edges: [] as GraphEdge[],
        nodeById: new Map<number, PositionedNode>(),
        startPos: { x: 0, y: 0 },
        goalPos: { x: 0, y: 0 },
        width: 0,
        height: 0,
        neighborMap: new Map<number, Set<number>>(),
      };
    }

    const rawById = new Map(nodes.map((n) => [n.work_item_id, n]));
    const layerCache = new Map<number, number>();
    const visiting = new Set<number>();

    const computeLayer = (id: number): number => {
      const cached = layerCache.get(id);
      if (cached !== undefined) return cached;
      if (visiting.has(id)) return 0; // Cycle guard.
      visiting.add(id);
      const node = rawById.get(id);
      let maxDepLayer = -1;
      if (node) {
        for (const depId of node.dependencies) {
          if (rawById.has(depId)) {
            maxDepLayer = Math.max(maxDepLayer, computeLayer(depId));
          }
        }
      }
      visiting.delete(id);
      const level = maxDepLayer + 1;
      layerCache.set(id, level);
      return level;
    };

    for (const node of nodes) computeLayer(node.work_item_id);

    const maxLayer = Math.max(...Array.from(layerCache.values()), 0);
    const layers: DagNode[][] = Array.from({ length: maxLayer + 1 }, () => []);
    for (const node of nodes) {
      layers[layerCache.get(node.work_item_id) ?? 0].push(node);
    }

    // Order each layer by average parent row index (barycenter) to minimize crossings.
    const rowIndexMap = new Map<number, number>();
    layers[0].sort((a, b) => a.work_item_id - b.work_item_id);
    layers[0].forEach((n, idx) => rowIndexMap.set(n.work_item_id, idx));

    for (let l = 1; l <= maxLayer; l++) {
      layers[l].sort((a, b) => {
        const score = (node: DagNode) => {
          const idxs = node.dependencies
            .map((d) => rowIndexMap.get(d))
            .filter((v): v is number => v !== undefined);
          if (idxs.length === 0) return node.work_item_id;
          return idxs.reduce((acc, v) => acc + v, 0) / idxs.length;
        };
        const sa = score(a);
        const sb = score(b);
        return sa !== sb ? sa - sb : a.work_item_id - b.work_item_id;
      });
      layers[l].forEach((n, idx) => rowIndexMap.set(n.work_item_id, idx));
    }

    const maxRows = Math.max(...layers.map((l) => l.length), 1);
    const contentH = maxRows * NODE_H + (maxRows - 1) * ROW_GAP;
    const height = contentH + PAD_Y * 2;
    const centerY = height / 2;

    const startX = PAD_X;
    const firstLayerX = startX + ANCHOR_W + COL_GAP;
    const goalX =
      firstLayerX + (maxLayer + 1) * NODE_W + maxLayer * COL_GAP + COL_GAP;
    const width = goalX + ANCHOR_W + PAD_X;

    const positioned: PositionedNode[] = [];
    const nodeById = new Map<number, PositionedNode>();

    for (let l = 0; l <= maxLayer; l++) {
      const colNodes = layers[l];
      const colH = colNodes.length * NODE_H + (colNodes.length - 1) * ROW_GAP;
      const startY = centerY - colH / 2;
      const x = firstLayerX + l * (NODE_W + COL_GAP);

      colNodes.forEach((node, idx) => {
        const p: PositionedNode = {
          node,
          effectiveState: resolveEffectiveWorkItemState(
            views,
            node.work_item_id,
            node.state,
          ),
          layer: l,
          x,
          y: startY + idx * (NODE_H + ROW_GAP),
        };
        positioned.push(p);
        nodeById.set(node.work_item_id, p);
      });
    }

    const hasIncoming = new Set<number>();
    const hasOutgoing = new Set<number>();
    const neighborMap = new Map<number, Set<number>>();
    const addNeighbor = (a: number, b: number) => {
      let s = neighborMap.get(a);
      if (!s) {
        s = new Set();
        neighborMap.set(a, s);
      }
      s.add(b);
    };

    const edges: GraphEdge[] = [];

    for (const p of positioned) {
      for (const depId of p.node.dependencies) {
        const dep = nodeById.get(depId);
        if (!dep) continue;
        hasIncoming.add(p.node.work_item_id);
        hasOutgoing.add(depId);
        addNeighbor(depId, p.node.work_item_id);
        addNeighbor(p.node.work_item_id, depId);

        const kind: GraphEdge["kind"] = isSatisfiedState(dep.effectiveState)
          ? "ok"
          : isFailedState(dep.effectiveState)
            ? "blocked"
            : "waiting";

        edges.push({
          key: `${depId}->${p.node.work_item_id}`,
          x1: dep.x + NODE_W,
          y1: dep.y + NODE_H / 2,
          x2: p.x,
          y2: p.y + NODE_H / 2,
          kind,
          fromId: depId,
          toId: p.node.work_item_id,
        });
      }
    }

    // Converging Start -> root nodes.
    for (const p of positioned) {
      if (!hasIncoming.has(p.node.work_item_id)) {
        edges.push({
          key: `start->${p.node.work_item_id}`,
          x1: startX + ANCHOR_W,
          y1: centerY,
          x2: p.x,
          y2: p.y + NODE_H / 2,
          kind: "start",
          toId: p.node.work_item_id,
        });
      }
      if (!hasOutgoing.has(p.node.work_item_id)) {
        edges.push({
          key: `${p.node.work_item_id}->goal`,
          x1: p.x + NODE_W,
          y1: p.y + NODE_H / 2,
          x2: goalX,
          y2: centerY,
          kind: "goal",
          fromId: p.node.work_item_id,
        });
      }
    }

    return {
      positioned,
      edges,
      nodeById,
      startPos: { x: startX, y: centerY - ANCHOR_H / 2 },
      goalPos: { x: goalX, y: centerY - ANCHOR_H / 2 },
      width,
      height,
      neighborMap,
    };
  }, [views]);

  const primaryBotForNode = (p: PositionedNode) => {
    const aid = p.node.attempts[p.node.attempts.length - 1]?.attempt_id;
    if (typeof aid !== "number") return null;
    return resolveBotForAttempt(views, settings, aid);
  };

  const edgeStyle = (kind: GraphEdge["kind"]) => {
    if (kind === "ok") {
      return {
        colorClass: "text-status-ok/70",
        dash: undefined,
        marker: "url(#flow-arrow-ok)",
      };
    }
    if (kind === "waiting") {
      return {
        colorClass: "text-status-warn/80",
        dash: "5 4",
        marker: "url(#flow-arrow-warn)",
      };
    }
    if (kind === "blocked") {
      return {
        colorClass: "text-status-danger/85",
        dash: "5 4",
        marker: "url(#flow-arrow-blocked)",
      };
    }
    return {
      colorClass: "text-fg-subtle/45",
      dash: undefined,
      marker: "url(#flow-arrow-muted)",
    };
  };

  const isEdgeHighlighted = (edge: GraphEdge) => {
    if (hoveredId === null) return true;
    return edge.fromId === hoveredId || edge.toId === hoveredId;
  };

  const isNodeHighlighted = (id: number) => {
    if (hoveredId === null) return true;
    if (id === hoveredId) return true;
    return layout.neighborMap.get(hoveredId)?.has(id) ?? false;
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">{t("dag.title")}</h1>
          <p className="text-xs text-fg-muted">{t("dag.subtitle")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-3">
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

          {layout.positioned.length > 0 && (
            <div className="inline-flex items-center gap-1 rounded-md border border-border bg-bg-surface p-0.5">
              <Button
                variant="ghost"
                size="icon"
                className="h-7 w-7"
                aria-label={t("dag.zoomOut")}
                onClick={() => setZoom((z) => Math.max(0.6, +(z - 0.1).toFixed(2)))}
              >
                <MagnifyingGlassMinus className="h-3.5 w-3.5" />
              </Button>
              <Button
                variant="ghost"
                size="sm"
                className="h-7 px-2 font-mono text-[11px] tabular-nums"
                title={t("dag.zoomReset")}
                onClick={() => setZoom(1)}
              >
                {Math.round(zoom * 100)}%
              </Button>
              <Button
                variant="ghost"
                size="icon"
                className="h-7 w-7"
                aria-label={t("dag.zoomIn")}
                onClick={() => setZoom((z) => Math.min(1.4, +(z + 0.1).toFixed(2)))}
              >
                <MagnifyingGlassPlus className="h-3.5 w-3.5" />
              </Button>
            </div>
          )}
        </div>
      </div>

      {layout.positioned.length === 0 ? (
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
                minWidth: "100%",
                minHeight: "100%",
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
                {/* SVG Bezier Edge Layer */}
                <svg
                  className="pointer-events-none absolute inset-0 overflow-visible"
                  width={layout.width}
                  height={layout.height}
                >
                  <defs>
                    <marker
                      id="flow-arrow-muted"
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
                        className="text-fg-subtle/60"
                      />
                    </marker>
                    <marker
                      id="flow-arrow-ok"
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
                        className="text-status-ok/80"
                      />
                    </marker>
                    <marker
                      id="flow-arrow-warn"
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
                        className="text-status-warn/90"
                      />
                    </marker>
                    <marker
                      id="flow-arrow-blocked"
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
                        className="text-status-danger/90"
                      />
                    </marker>
                  </defs>

                  {layout.edges.map((edge) => {
                    const style = edgeStyle(edge.kind);
                    const dx = Math.max(40, Math.abs(edge.x2 - edge.x1) * 0.5);
                    const d = `M ${edge.x1} ${edge.y1} C ${edge.x1 + dx} ${edge.y1}, ${edge.x2 - dx} ${edge.y2}, ${edge.x2} ${edge.y2}`;
                    const active = isEdgeHighlighted(edge);
                    return (
                      <path
                        key={edge.key}
                        d={d}
                        fill="none"
                        stroke="currentColor"
                        strokeWidth={hoveredId !== null && active ? 2.25 : 1.5}
                        strokeDasharray={style.dash}
                        markerEnd={style.marker}
                        className={cn(
                          style.colorClass,
                          "transition-opacity duration-150",
                          active ? "opacity-100" : "opacity-20",
                        )}
                      />
                    );
                  })}
                </svg>

                {/* Left Converging Start Anchor */}
                <div
                  className="absolute flex items-center justify-center gap-1.5 rounded-full border border-border-strong bg-bg-elevated px-3 text-xs font-medium text-fg shadow-sm"
                  style={{
                    left: layout.startPos.x,
                    top: layout.startPos.y,
                    width: ANCHOR_W,
                    height: ANCHOR_H,
                  }}
                >
                  <Play className="h-3.5 w-3.5 shrink-0 text-status-info" weight="fill" />
                  <span className="truncate">{t("dag.startNode")}</span>
                </div>

                {/* Right Converging Goal Anchor */}
                <div
                  className="absolute flex items-center justify-center gap-1.5 rounded-full border border-border-strong bg-bg-elevated px-3 text-xs font-medium text-fg shadow-sm"
                  style={{
                    left: layout.goalPos.x,
                    top: layout.goalPos.y,
                    width: ANCHOR_W,
                    height: ANCHOR_H,
                  }}
                >
                  <FlagCheckered
                    className="h-3.5 w-3.5 shrink-0 text-status-ok"
                    weight="fill"
                  />
                  <span className="truncate">{t("dag.goalNode")}</span>
                </div>

                {/* Task Nodes */}
                {layout.positioned.map((p) => {
                  const nodeBot = primaryBotForNode(p);
                  const blockingDeps = p.node.dependencies.filter((depId) => {
                    const dep = layout.nodeById.get(depId);
                    return dep && !isSatisfiedState(dep.effectiveState);
                  });
                  const highlighted = isNodeHighlighted(p.node.work_item_id);

                  return (
                    <Card
                      key={p.node.work_item_id}
                      onMouseEnter={() => setHoveredId(p.node.work_item_id)}
                      onMouseLeave={() => setHoveredId(null)}
                      className={cn(
                        "absolute flex flex-col justify-between overflow-hidden bg-bg-elevated transition-all duration-150",
                        hoveredId === p.node.work_item_id
                          ? "border-border-strong shadow-panel"
                          : "border-border",
                        highlighted ? "opacity-100" : "opacity-35",
                      )}
                      style={{
                        left: p.x,
                        top: p.y,
                        width: NODE_W,
                        height: NODE_H,
                      }}
                    >
                      <CardContent className="flex h-full flex-col justify-between gap-2 p-3">
                        {/* Header row: avatar + id + state badge */}
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-1.5">
                            {nodeBot && (
                              <BotAvatar
                                avatar={nodeBot.avatar}
                                size={20}
                                label={nodeBot.name}
                              />
                            )}
                            <span className="font-mono text-[11px] text-fg-subtle">
                              #{p.node.work_item_id}
                            </span>
                          </div>
                          <Badge variant={stateTone(p.effectiveState)}>
                            {translateState(t, p.effectiveState)}
                          </Badge>
                        </div>

                        {/* Title */}
                        <Button
                          variant="ghost"
                          type="button"
                          onClick={() => onSelectThread(p.node.work_item_id)}
                          className="h-auto w-full justify-start p-0 text-left hover:bg-transparent"
                        >
                          <span className="line-clamp-2 break-words whitespace-normal text-xs font-semibold leading-snug text-fg hover:text-accent">
                            {p.node.title}
                          </span>
                        </Button>

                        {/* Blocking hint if upstream not finished */}
                        {blockingDeps.length > 0 && (
                          <div className="flex items-center gap-1 truncate rounded bg-status-warn/10 px-1.5 py-0.5 text-[10px] text-status-warn">
                            <WarningCircle className="h-3 w-3 shrink-0" />
                            <span className="truncate">
                              {t("dag.blockedBy", {
                                ids: blockingDeps.map((id) => `#${id}`).join(", "),
                              })}
                            </span>
                          </div>
                        )}

                        {/* Bottom row: attempt chips + add dependent task */}
                        <div className="flex items-center justify-between gap-1.5">
                          <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
                            {p.node.attempts.length === 0 ? (
                              <span className="truncate text-[10px] text-fg-subtle">
                                {t("dag.noAttempts")}
                              </span>
                            ) : (
                              p.node.attempts.slice(-2).map((att) => {
                                const bot = resolveBotForAttempt(
                                  views,
                                  settings,
                                  att.attempt_id,
                                );
                                const tone = stateTone(att.state);
                                const dotClass =
                                  tone === "ok"
                                    ? "bg-status-ok"
                                    : tone === "warn"
                                      ? "bg-status-warn"
                                      : tone === "danger"
                                        ? "bg-status-danger"
                                        : tone === "info"
                                          ? "bg-status-info"
                                          : "bg-fg-subtle";
                                return (
                                  <Button
                                    variant="ghost"
                                    key={att.attempt_id}
                                    type="button"
                                    onClick={() =>
                                      onOpenAttempt(
                                        p.node.work_item_id,
                                        att.attempt_id,
                                      )
                                    }
                                    className="press-scale inline-flex h-6 shrink-0 items-center gap-1 rounded border border-border bg-bg-base px-1.5 text-[10px] hover:border-border-strong"
                                  >
                                    <span
                                      className={cn(
                                        "h-1.5 w-1.5 rounded-full",
                                        dotClass,
                                      )}
                                    />
                                    <BotAvatar avatar={bot.avatar} size={14} />
                                    <span className="font-mono text-fg-muted">
                                      #{att.attempt_id}
                                    </span>
                                  </Button>
                                );
                              })
                            )}
                          </div>

                          <Button
                            variant="outline"
                            size="sm"
                            className="h-6 shrink-0 gap-1 px-2 text-[10px]"
                            onClick={() => onAddDependentTask(p.node.work_item_id)}
                            title={t("dag.dependentTask")}
                          >
                            <Plus className="h-3 w-3" />
                          </Button>
                        </div>
                      </CardContent>
                    </Card>
                  );
                })}
              </div>
            </div>
          </ScrollArea>
        </Card>
      )}
    </div>
  );
}
