import { useState, type PointerEvent } from "react";
import {
  ArrowsOutLineHorizontal,
  CaretLeft,
  CaretRight,
  Check,
  Columns,
  PaperPlaneTilt,
  SidebarSimple,
  SlidersHorizontal,
  X,
} from "@phosphor-icons/react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/components/ui/resizable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Separator } from "@/components/ui/separator";
import { Slider } from "@/components/ui/slider";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { PluginProps, PluginStorage } from "../registry";
import { ImportDialog, type Pair } from "./ImportDialog";
import { examples, Preview, type Suggestion } from "./Preview";

const statuses = ["pending", "accepted", "dismissed"] as const;
type Status = (typeof statuses)[number];
const filters = ["all", ...statuses] as const;
const statusLabel = {
  all: "review.all",
  pending: "review.pending",
  accepted: "review.accepted",
  dismissed: "review.dismissed",
} as const;
const toggleStyle =
  "rounded-md px-2 data-[state=on]:bg-secondary data-[state=on]:shadow-sm";
const storageKey = "tomo.review.status";

function readStatuses(storage: PluginStorage): Record<string, Status> {
  const filterValid = (raw: unknown): Record<string, Status> => {
    if (!raw || typeof raw !== "object") return {};
    return Object.fromEntries(
      Object.entries(raw as Record<string, unknown>).filter(([, v]) =>
        statuses.some((status) => v === status),
      ),
    ) as Record<string, Status>;
  };
  const scoped = storage.get<Record<string, unknown> | null>("status", null);
  if (scoped !== null) return filterValid(scoped);
  try {
    const legacy = localStorage.getItem(storageKey);
    if (legacy) {
      const migrated = filterValid(JSON.parse(legacy));
      storage.set("status", migrated);
      return migrated;
    }
  } catch {
    /* Ignore legacy migration errors. */
  }
  return {};
}

function StatusBadge({ status }: { status: Status }) {
  const { t } = useI18n();
  return (
    <Badge
      variant={status === "accepted" ? "ok" : "neutral"}
      className="rounded-full px-2 py-1 text-[10px]"
    >
      {status === "pending" && (
        <span className="h-1.5 w-1.5 rounded-full bg-status-warn" />
      )}
      {t(statusLabel[status])}
    </Badge>
  );
}

function Comparison({ item, curtain }: { item: Suggestion; curtain: boolean }) {
  const { t } = useI18n();
  const [split, setSplit] = useState(50);
  function move(e: PointerEvent<HTMLDivElement>) {
    const rect = e.currentTarget.getBoundingClientRect();
    setSplit(
      Math.round(
        Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)) * 100,
      ),
    );
  }
  const sides = [false, true] as const;
  if (!curtain)
    return (
      <div className="grid h-full min-h-[350px] grid-cols-[repeat(auto-fit,minmax(min(100%,260px),1fr))] gap-4">
        {sides.map((after) => (
          <Card
            key={String(after)}
            className="relative flex min-h-[320px] min-w-0 flex-col overflow-hidden rounded-2xl bg-background"
          >
            <div className="flex items-center gap-2 bg-sidebar px-4 py-3 text-xs font-medium">
              <span
                className={cn(
                  "h-2 w-2 rounded-full",
                  after ? "bg-status-ok" : "bg-muted-foreground",
                )}
              />
              {t(after ? "review.after" : "review.before")}
            </div>
            <Separator />
            <div className="relative flex min-h-0 flex-1 items-center">
              <Preview item={item} after={after} />
            </div>
          </Card>
        ))}
      </div>
    );
  return (
    <div className="flex h-full min-h-[390px] flex-col gap-4">
      <Card
        className="relative isolate flex min-h-[330px] flex-1 cursor-ew-resize touch-none select-none items-center overflow-hidden rounded-2xl bg-background"
        onPointerDown={(e) => {
          if (!e.isPrimary || e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          move(e);
        }}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) move(e);
        }}
        onPointerUp={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId))
            e.currentTarget.releasePointerCapture(e.pointerId);
        }}
      >
        {[true, false].map((after) => (
          <div
            key={String(after)}
            inert
            className="pointer-events-none absolute inset-0 flex items-center bg-background"
            style={
              after
                ? undefined
                : { clipPath: "inset(0 " + (100 - split) + "% 0 0)" }
            }
          >
            <Preview item={item} after={after} />
          </div>
        ))}
        <div
          className="pointer-events-none absolute inset-y-0 w-px bg-foreground/75"
          style={{ left: split + "%" }}
        >
          <Badge className="absolute left-1/2 top-1/2 h-9 -translate-x-1/2 -translate-y-1/2 rounded-full border-border-strong bg-background px-1 text-foreground shadow-sm">
            <ArrowsOutLineHorizontal size={15} />
          </Badge>
        </div>
        {sides.map((after) => (
          <Badge
            key={String(after)}
            className={cn(
              "pointer-events-none absolute top-3 rounded-full bg-card px-3 py-1.5",
              after ? "right-3" : "left-3",
            )}
          >
            {t(after ? "review.after" : "review.before")}
          </Badge>
        ))}
      </Card>
      <div className="flex items-center gap-4 px-2">
        <Slider
          value={[split]}
          min={0}
          max={100}
          step={1}
          onValueChange={([value]) => setSplit(value)}
          aria-label={t("review.drag")}
          className="h-7"
        />
        <span className="w-12 text-right text-xs tabular-nums">{split}%</span>
      </div>
    </div>
  );
}

export function UiReviewWorkbench({ host }: PluginProps) {
  const { isDesktop } = host.env;
  const { open: panelOpen, setOpen: setPanelOpen, autoHide } = host.panel;
  const onDispatch = host.dispatch;
  const { t } = useI18n();
  const [filter, setFilter] = useState<(typeof filters)[number]>("all");
  const [selected, setSelected] = useState<string>(examples[0][0]);
  const [curtain, setCurtain] = useState(false);
  const [state, setState] = useState(() => readStatuses(host.storage));
  const [imports, setImports] = useState<{ id: string; pair: Pair }[]>([]);
  const items: Suggestion[] = [
    ...imports.map(({ id, pair }) => ({
      id,
      pair,
      title: pair.after.name,
      path: pair.before.name + " → " + pair.after.name,
      reason: t("review.custom"),
    })),
    ...examples.map(([id, file, title, why]) => ({
      id,
      title: t(title),
      path: "web/src/components/" + file + ".tsx",
      reason: t(why),
    })),
  ];
  const statusOf = (id: string) => state[id] ?? "pending";
  const visible = items.filter(
    (item) => filter === "all" || statusOf(item.id) === filter,
  );
  const index = Math.max(
    0,
    visible.findIndex((item) => item.id === selected),
  );
  const item = visible[index];
  function mark(status: Status) {
    const next = { ...state, [item.id]: status };
    setState(next);
    host.storage.set("status", next);
    if (filter !== "all" && filter !== status)
      setSelected((visible[index + 1] ?? visible[index - 1] ?? item).id);
  }
  function select(id: string) {
    setSelected(id);
    if (!isDesktop || autoHide) setPanelOpen(false);
  }
  const toggle = (
    <Tip label={t(panelOpen ? "sidebar.collapse" : "sidebar.expand")}>
      <Button
        variant="ghost"
        size="icon"
        aria-label={t(panelOpen ? "sidebar.collapse" : "sidebar.expand")}
        onClick={() => setPanelOpen(!panelOpen)}
      >
        <SidebarSimple size={18} />
      </Button>
    </Tip>
  );
  const list = (
    <div className="flex h-full flex-col gap-3 bg-sidebar px-3 py-4">
      <div className="flex items-center justify-between gap-1 pl-1">
        <h1 className="text-sm font-semibold">{t("review.name")}</h1>
        {toggle}
      </div>
      <ImportDialog
        onAdd={(pair) => {
          const id = pair.before.fingerprint + "." + pair.after.fingerprint;
          setImports((prev) => [
            { pair, id },
            ...prev.filter((entry) => entry.id !== id),
          ]);
          setFilter("all");
          select(id);
        }}
      />
      <ToggleGroup
        type="single"
        className="flex-wrap justify-between rounded-lg"
        value={filter}
        onValueChange={(v) => {
          if (v) setFilter(v as typeof filter);
        }}
      >
        {filters.map((key) => (
          <ToggleGroupItem
            key={key}
            value={key}
            className={cn(toggleStyle, "grow px-1 text-[11px]")}
          >
            {t(statusLabel[key])}
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
      <Separator />
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        {visible.map((entry, i) => (
          <Button
            key={entry.id}
            variant="ghost"
            aria-pressed={item === entry}
            onClick={() => select(entry.id)}
            className={cn(
              "mb-1 h-auto w-full flex-col items-start gap-2 rounded-xl p-3 text-left",
              item === entry && "bg-sidebar-accent text-foreground",
            )}
          >
            <span className="w-full whitespace-normal break-words text-[13px] font-medium leading-relaxed text-foreground">
              {entry.title}
            </span>
            <span className="flex w-full items-center justify-between gap-1">
              <span className="truncate font-mono text-[10px] text-muted-foreground">
                {String(i + 1).padStart(2, "0")} · {entry.path.split("/").pop()}
              </span>
              <StatusBadge status={statusOf(entry.id)} />
            </span>
          </Button>
        ))}
      </ScrollArea>
    </div>
  );
  const main = (
    <main className="flex h-full min-w-0 flex-1 flex-col bg-background">
      <div className="flex flex-wrap items-center justify-between gap-3 p-4 sm:p-6">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {!panelOpen && toggle}
          <h2 className="break-words [overflow-wrap:anywhere] text-lg font-semibold tracking-tight">
            {item?.title ?? t("review.empty")}
          </h2>
          {item && <StatusBadge status={statusOf(item.id)} />}
        </div>
        <ToggleGroup
          type="single"
          className="flex-wrap rounded-lg"
          value={curtain ? "drag" : "side"}
          onValueChange={(v) => {
            if (v) setCurtain(v === "drag");
          }}
        >
          <ToggleGroupItem
            value="side"
            className={cn(toggleStyle, "gap-1.5 py-1.5")}
          >
            <Columns size={15} />
            {t("review.side")}
          </ToggleGroupItem>
          <ToggleGroupItem
            value="drag"
            className={cn(toggleStyle, "gap-1.5 py-1.5")}
          >
            <SlidersHorizontal size={15} />
            {t("review.drag")}
          </ToggleGroupItem>
        </ToggleGroup>
      </div>
      {item ? (
        <>
          <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pb-4 sm:px-6 sm:pb-6">
            <div className="flex flex-wrap items-center gap-3">
              <Badge className="max-w-full truncate rounded-md px-2 py-1 font-mono">
                <span className="truncate">{item.path}</span>
              </Badge>
              <p className="text-sm leading-relaxed text-muted-foreground">
                {item.reason}
              </p>
            </div>
            <div className="min-h-fit flex-1">
              <Comparison key={item.id} item={item} curtain={curtain} />
            </div>
          </div>
          <Separator />
          <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 p-4 sm:px-6">
            <div className="flex items-center gap-1">
              <Button
                variant="ghost"
                disabled={!index}
                onClick={() => select(visible[index - 1].id)}
              >
                <CaretLeft size={14} />
                {t("review.prev")}
              </Button>
              <span className="text-xs tabular-nums text-muted-foreground">
                {index + 1} / {visible.length}
              </span>
              <Button
                variant="ghost"
                disabled={index === visible.length - 1}
                onClick={() => select(visible[index + 1].id)}
              >
                {t("review.next")}
                <CaretRight size={14} />
              </Button>
            </div>
            <div className="flex flex-wrap gap-2">
              <Button
                variant="ghost"
                disabled={statusOf(item.id) === "dismissed"}
                onClick={() => mark("dismissed")}
              >
                <X size={14} />
                {t("review.dismiss")}
              </Button>
              <Button
                variant="outline"
                disabled={statusOf(item.id) === "accepted"}
                onClick={() => mark("accepted")}
              >
                <Check size={14} />
                {t("review.accept")}
              </Button>
              <Button
                variant="default"
                onClick={() => {
                  onDispatch(
                    [
                      t("review.name") + " · " + item.title,
                      item.path,
                      item.reason,
                      t("review.criteria"),
                    ].join("\n"),
                  );
                }}
              >
                <PaperPlaneTilt size={14} />
                {t("review.assign")}
              </Button>
            </div>
          </div>
        </>
      ) : (
        <Button className="m-auto" onClick={() => setFilter("all")}>
          {t("review.all")}
        </Button>
      )}
    </main>
  );
  return (
    <div className="flex min-w-0 flex-1 flex-col">
      {isDesktop ? (
        <ResizablePanelGroup orientation="horizontal" className="flex-1">
          {panelOpen && (
            <>
              <ResizablePanel
                id="suggestions"
                defaultSize="296px"
                minSize="245px"
                maxSize="420px"
              >
                {list}
              </ResizablePanel>
              <ResizableHandle />
            </>
          )}
          <ResizablePanel id="review" minSize="360px">
            {main}
          </ResizablePanel>
        </ResizablePanelGroup>
      ) : (
        <>
          <Sheet open={panelOpen} onOpenChange={setPanelOpen}>
            <SheetContent
              side="left"
              className="w-80"
              aria-describedby={undefined}
            >
              <SheetTitle className="sr-only">{t("review.name")}</SheetTitle>
              {list}
            </SheetContent>
          </Sheet>
          {main}
        </>
      )}
    </div>
  );
}
