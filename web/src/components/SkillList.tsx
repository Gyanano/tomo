import { useCallback, useEffect, useState, type ReactNode } from "react";
import { ArrowsClockwise, BookOpenText, CaretDown, CopySimple, DotsThree, FolderOpen, LinkSimple, Plus, Trash, Warning } from "@phosphor-icons/react";
import {
  changeSkill,
  installSkill,
  listSkills,
  lookAtSkill,
  openSkillFolder,
  removeSkill,
  startConnection,
  switchSkill,
  type SkillSwitch,
} from "@/lib/api";
import { BUILTIN_SKILL_SOURCE } from "@/lib/bots";
import { useI18n } from "@/lib/i18n";
import type { BotProfile, Connection, DiscoveredSkill, McpServerEntry, SkillLook, SkillsResponse, SkillUnit } from "@/lib/types";
import { cn } from "@/lib/utils";
import { AddSkill, SkillContents, skillProblem, words, type SkillSource } from "@/components/AddSkill";
import { useConnections } from "@/components/ConnectorsPane";
import { Alert, AlertDescription } from "@/components/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

const TOOLS: Record<string, string> = { claude: "Claude Code", agents: "Agents", gemini: "Gemini" };

/** Told to every list that is open, as the settings and a Bot's page can be at the same time. */
const CHANGED = "tomo-skills-changed";

/** Skills and what can be done with them, for one Bot or for the whole library. */
function useSkills(token: string | null, bot?: BotProfile) {
  const { t } = useI18n();
  const botId = bot?.id ?? null;
  const [found, setFound] = useState<SkillsResponse | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const [update, setUpdate] = useState<{ look: SkillLook; from: SkillSource } | null>(null);

  const load = useCallback(async () => {
    try {
      setFound(await listSkills(undefined, token, botId));
      setProblem("");
    } catch (err) {
      setProblem(skillProblem(t, err));
    }
  }, [token, botId]);
  useEffect(() => {
    setFound(null);
    void load();
    const again = () => void load();
    window.addEventListener(CHANGED, again);
    return () => window.removeEventListener(CHANGED, again);
  }, [load]);
  const changed = () => void window.dispatchEvent(new Event(CHANGED));

  const act = async (work: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await work();
    } catch (err) {
      toast.error(t("skills.failed"), { description: skillProblem(t, err) });
    }
    changed();
    setBusy(false);
  };
  const check = (unit: SkillUnit) =>
    act(async () => {
      const at = unit.source.indexOf("#");
      const from = { source: at < 0 ? unit.source : unit.source.slice(0, at), path: at < 0 ? "" : unit.source.slice(at + 1) };
      const look = await lookAtSkill(token, from, true);
      if (look.same) toast.success(t("skills.newest", { name: unit.name }));
      else if (look.asks || !look.skill) setUpdate({ look, from });
      else {
        await installSkill(token, from);
        toast.success(t("skills.updated", { name: unit.name }));
      }
    });
  return { found, problem, busy, changed, act, check, update, setUpdate };
}

/** One source: a single skill, or several that came together. */
function SkillRow({ unit, control, menu, token, connections, disabled, onApprove, onOpenConnectors, badges, children }: {
  unit: SkillUnit;
  control?: ReactNode;
  menu: ReactNode;
  token: string | null;
  connections: Connection[];
  disabled: boolean;
  onApprove: () => void;
  onOpenConnectors: () => void;
  badges?: ReactNode;
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const [more, setMore] = useState(false);
  const waits = unit.servers.some((s) => !s.approved) || unit.lacks_packages !== null;
  const parts = [
    unit.skills.length > 0 && t("skills.count", { count: unit.skills.length }),
    unit.servers.length > 0 && t("skills.servers", { count: unit.servers.length }),
    unit.version && `v${unit.version}`,
  ].filter(Boolean);
  const alone = unit.skills.length === 1 && unit.servers.length === 0 && !unit.lacks_packages && !children;
  return (
    <Card data-testid={`skill-${unit.id}`} className="min-w-0 bg-bg-surface">
      <Collapsible open={more} onOpenChange={setMore}>
        <div className="flex flex-col gap-1 p-2.5">
          <div className="flex items-center gap-1.5">
            <span className="min-w-0 truncate text-xs font-medium text-fg" title={unit.name}>{unit.name}</span>
            {badges}
            {waits && <Warning className="h-3.5 w-3.5 shrink-0 text-status-warn" aria-label={t("skills.needsYou")} />}
            <div className="ml-auto flex shrink-0 items-center gap-1">
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="ghost" size="icon-sm" type="button" disabled={disabled} aria-label={t("skills.more", { name: unit.name })} className="h-6 w-6">
                    <DotsThree className="h-4 w-4" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">{menu}</DropdownMenuContent>
              </DropdownMenu>
              {control}
            </div>
          </div>
          {unit.description && <p className="line-clamp-2 text-[11px] leading-relaxed text-fg-muted">{unit.description}</p>}
          {!alone && (
            <CollapsibleTrigger asChild>
              <Button variant="ghost" size="sm" type="button" className="-ml-1.5 h-6 gap-1 self-start px-1.5 text-[11px] font-normal text-fg-subtle">
                {parts.join(" · ")}
                <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !more && "-rotate-90")} />
              </Button>
            </CollapsibleTrigger>
          )}
        </div>
        <CollapsibleContent>
          <div className="flex flex-col gap-3 border-t border-border/60 p-2.5">
            {children}
            <SkillContents
              skill={unit}
              connections={connections}
              onApprove={disabled ? undefined : onApprove}
              onSignIn={(service) => void startConnection(token, service).then(onOpenConnectors, (err) => toast.error(t("connect.failed"), { description: words(err) }))}
            />
            {unit.source && <p className="truncate font-mono text-[10px] text-fg-subtle" title={unit.source}>{unit.source}</p>}
          </div>
        </CollapsibleContent>
      </Collapsible>
    </Card>
  );
}

/** A part of the list that can be folded, with a search when it is long. */
function Fold({ title, items, filterLabel, children }: {
  title: string;
  items: SkillUnit[];
  filterLabel: string;
  children: (shown: SkillUnit[]) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState("");
  const wanted = filter.trim().toLowerCase();
  if (items.length === 0) return null;
  return (
    <Collapsible open={open} onOpenChange={setOpen}>
      <CollapsibleTrigger asChild>
        <Button variant="ghost" size="sm" type="button" className="h-7 w-full justify-start gap-1 px-1 text-[11px] font-medium text-fg-muted">
          <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !open && "-rotate-90")} />
          {title}
          <span className="font-normal text-fg-subtle">{items.length}</span>
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <div className="flex flex-col gap-1.5 pt-1">
          {items.length > 8 && (
            <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder={filterLabel} aria-label={filterLabel} className="h-8 text-xs" />
          )}
          {children(items.filter((u) => `${u.name} ${u.description}`.toLowerCase().includes(wanted)))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}

const Heading = ({ children }: { children: ReactNode }) => <h3 className="px-0.5 text-[11px] font-medium text-fg-muted">{children}</h3>;

/** What one Bot has: a switch for everything in the library, and what it wrote itself. */
export function BotSkills({ bot, token, hasToken, mcpServers, onToggle, onSettingsChanged, onOpenSettings }: {
  bot: BotProfile;
  token: string | null;
  hasToken: boolean;
  mcpServers: McpServerEntry[];
  /** For skills that the settings hold: those of Tomo and those that the Bot wrote. */
  onToggle: (skill: string, enabled: boolean, builtin: boolean) => Promise<void>;
  onSettingsChanged: () => void;
  onOpenSettings: (tab: "skills" | "mcp" | "connectors") => void;
}) {
  const { t } = useI18n();
  const { found, problem, busy, changed, act, check, update, setUpdate } = useSkills(token, bot);
  const { view } = useConnections(token);
  const [adding, setAdding] = useState(false);
  const disabled = !hasToken || busy;
  const change = (unit: { id: string }, to: SkillSwitch) => void act(() => switchSkill(token, bot.id, unit.id, to));
  const has = (unit: SkillUnit) => unit.global || unit.bots.includes(bot.id);
  const units = found?.library ?? [];
  const mine = units.filter((u) => u.origin === "library" || has(u));
  const others = units.filter((u) => u.origin !== "library" && !has(u));
  const own = (found?.skills ?? []).filter((s) => s.source === "bot");
  const builtin = (found?.skills ?? []).filter((s) => s.source === BUILTIN_SKILL_SOURCE);
  const servers = mcpServers.filter((s) => s.enabled && (s.allowed_bots.length === 0 || s.allowed_bots.includes(bot.id)));

  const row = (unit: SkillUnit) => {
    const copied = unit.copies.includes(bot.id);
    return (
      <SkillRow
        key={unit.id}
        unit={unit}
        token={token}
        connections={view?.connections ?? []}
        disabled={disabled}
        onApprove={() => void act(() => changeSkill(token, unit.id, { approve: true }))}
        onOpenConnectors={() => onOpenSettings("connectors")}
        badges={
          <>
            {unit.global && <Badge className="shrink-0 text-[9px]">{t("skills.global")}</Badge>}
            {unit.origin !== "library" && <Badge className="shrink-0 text-[9px]">{TOOLS[unit.origin] ?? unit.origin}</Badge>}
            {copied && <Badge variant="info" className="shrink-0 text-[9px]">{t("skills.apart")}</Badge>}
          </>
        }
        control={
          <Switch
            checked={has(unit)}
            disabled={disabled || unit.global}
            title={unit.global ? t("skills.globalHint") : undefined}
            aria-label={t("skills.enable", { name: unit.name })}
            onCheckedChange={(on) => change(unit, on ? "on" : "off")}
          />
        }
        menu={
          <>
            {unit.origin === "library" && unit.source && (
              <DropdownMenuItem onSelect={() => void check(unit)}>
                <ArrowsClockwise className="h-3.5 w-3.5" />
                {t("skills.check")}
              </DropdownMenuItem>
            )}
            {copied ? (
              <DropdownMenuItem onSelect={() => change(unit, "original")}>
                <LinkSimple className="h-3.5 w-3.5" />
                {t("skills.backToLibrary")}
              </DropdownMenuItem>
            ) : (
              <DropdownMenuItem onSelect={() => change(unit, "copy")}>
                <CopySimple className="h-3.5 w-3.5" />
                {t("skills.copyForBot")}
              </DropdownMenuItem>
            )}
            <DropdownMenuItem onSelect={() => void act(() => openSkillFolder(token, unit.id, bot.id))}>
              <FolderOpen className="h-3.5 w-3.5" />
              {t("skills.showData")}
            </DropdownMenuItem>
          </>
        }
      />
    );
  };
  const plain = (skill: DiscoveredSkill, menu?: ReactNode) => (
    <Card key={skill.name} data-testid={`skill-${skill.source}-${skill.name}`} className="flex min-w-0 flex-col gap-1 bg-bg-surface p-2.5">
      <div className="flex items-center gap-1.5">
        <span className="min-w-0 truncate text-xs font-medium text-fg">{skill.name}</span>
        <div className="ml-auto flex shrink-0 items-center gap-1">
          {menu}
          <Switch
            checked={skill.enabled}
            disabled={disabled}
            aria-label={t("skills.enable", { name: skill.name })}
            onCheckedChange={(on) => void act(() => onToggle(skill.name, on, skill.source === BUILTIN_SKILL_SOURCE))}
          />
        </div>
      </div>
      {skill.description && <p className="line-clamp-2 text-[11px] leading-relaxed text-fg-muted">{skill.description}</p>}
    </Card>
  );

  return (
    <div data-testid="bot-skills" className="flex min-w-0 flex-col gap-4">
      <section className="flex flex-col gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <Heading>{t("skills.library")}</Heading>
          <div className="flex items-center gap-1">
            <Button variant="ghost" size="sm" type="button" className="h-7 text-[11px]" onClick={() => onOpenSettings("skills")}>{t("skills.manage")}</Button>
            <Button variant="outline" size="sm" type="button" className="h-7 text-[11px]" disabled={disabled} onClick={() => setAdding(true)}>
              <Plus className="h-3 w-3" />
              {t("skills.add")}
            </Button>
          </div>
        </div>
        {problem && <p className="text-[11px] text-status-danger [overflow-wrap:anywhere]">{t("skills.loadFailed")}: {problem}</p>}
        {!found && !problem && <Skeleton className="h-20" />}
        {found && mine.length === 0 && <p className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] leading-relaxed text-fg-subtle">{t("skills.none")}</p>}
        {mine.map(row)}
        <Fold title={t("skills.otherTools")} items={others} filterLabel={t("skills.filter")}>{(shown) => shown.map(row)}</Fold>
      </section>
      {own.length > 0 && (
        <section className="flex flex-col gap-1.5">
          <Heading>{t("skills.own", { name: bot.name })}</Heading>
          {own.map((skill) => plain(skill, (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="icon-sm" type="button" disabled={disabled} aria-label={t("skills.more", { name: skill.name })} className="h-6 w-6">
                  <DotsThree className="h-4 w-4" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuItem onSelect={() => void act(() => switchSkill(token, bot.id, skill.name, "library").then(onSettingsChanged))}>
                  <BookOpenText className="h-3.5 w-3.5" />
                  {t("skills.toLibrary")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          )))}
        </section>
      )}
      {servers.length > 0 && (
        <section className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between gap-2">
            <Heading>{t("settings.tabMcp")}</Heading>
            <Button variant="ghost" size="sm" type="button" className="h-7 text-[11px]" onClick={() => onOpenSettings("mcp")}>{t("skills.manage")}</Button>
          </div>
          {servers.map((server) => (
            <Card key={server.id} className="flex min-w-0 items-center gap-1.5 bg-bg-surface p-2.5">
              <span className="min-w-0 truncate text-xs font-medium text-fg">{server.name}</span>
              {server.allowed_bots.length === 0 && <Badge className="shrink-0 text-[9px]">{t("skills.global")}</Badge>}
            </Card>
          ))}
        </section>
      )}
      {builtin.length > 0 && (
        <section className="flex flex-col gap-1.5">
          <Heading>{t("skills.builtinTitle")}</Heading>
          {builtin.map((skill) => plain(skill))}
        </section>
      )}
      <AddSkill
        open={adding || update !== null}
        token={token}
        bot={update ? undefined : bot}
        update={update}
        elsewhere={found?.in_claude_code ?? []}
        onOpenChange={(open) => {
          if (open) return;
          setAdding(false);
          setUpdate(null);
        }}
        onAdded={changed}
      />
    </div>
  );
}

/** The library: what there is, who has it, and what all Bots have. */
export function SkillsPane({ token, bots, disabled: locked, onOpenConnectors }: {
  token: string | null;
  bots: BotProfile[];
  disabled: boolean;
  onOpenConnectors: () => void;
}) {
  const { t } = useI18n();
  const { found, problem, busy, changed, act, check, update, setUpdate } = useSkills(token);
  const { view } = useConnections(token);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<SkillUnit | null>(null);
  const [withData, setWithData] = useState(false);
  const disabled = locked || busy;
  const units = found?.library ?? [];
  const used = (unit: SkillUnit) => unit.global || unit.bots.length > 0;
  const shown = units.filter((u) => u.origin === "library" || used(u));
  const names = (unit: SkillUnit) => bots.filter((b) => unit.global || unit.bots.includes(b.id)).map((b) => b.name).join(t("skills.comma"));

  const row = (unit: SkillUnit) => (
    <SkillRow
      key={unit.id}
      unit={unit}
      token={token}
      connections={view?.connections ?? []}
      disabled={disabled}
      onApprove={() => void act(() => changeSkill(token, unit.id, { approve: true }))}
      onOpenConnectors={onOpenConnectors}
      badges={
        <span className="min-w-0 truncate text-[11px] text-fg-subtle">
          {unit.origin !== "library" && `${TOOLS[unit.origin] ?? unit.origin} · `}
          {unit.global ? t("skills.allBots") : names(unit) || t("skills.nobody")}
        </span>
      }
      control={
        <Label className="flex items-center gap-1.5 text-[11px] font-normal text-fg-muted">
          {t("skills.global")}
          <Switch checked={unit.global} disabled={disabled} aria-label={t("skills.globalFor", { name: unit.name })} onCheckedChange={(global) => void act(() => changeSkill(token, unit.id, { global }))} />
        </Label>
      }
      menu={
        <>
          {unit.origin === "library" && unit.source && (
            <DropdownMenuItem onSelect={() => void check(unit)}>
              <ArrowsClockwise className="h-3.5 w-3.5" />
              {t("skills.check")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onSelect={() => void act(() => openSkillFolder(token, unit.id))}>
            <FolderOpen className="h-3.5 w-3.5" />
            {t("skills.showFolder")}
          </DropdownMenuItem>
          {unit.origin === "library" && (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                className="text-status-danger"
                onSelect={() => {
                  setWithData(false);
                  setRemoving(unit);
                }}
              >
                <Trash className="h-3.5 w-3.5" />
                {t("skills.remove")}
              </DropdownMenuItem>
            </>
          )}
        </>
      }
    >
      <section className="flex flex-col gap-1.5 text-[11px]">
        <h4 className="font-medium text-fg">{t("skills.whoHasIt")}</h4>
        <ToggleGroup
          type="multiple"
          value={unit.global ? bots.map((b) => b.id) : unit.bots}
          disabled={disabled || unit.global}
          onValueChange={(chosen) => {
            const changed = bots.find((b) => chosen.includes(b.id) !== unit.bots.includes(b.id));
            if (changed) void act(() => switchSkill(token, changed.id, unit.id, chosen.includes(changed.id) ? "on" : "off"));
          }}
          aria-label={t("skills.whoHasIt")}
          className="flex-wrap self-start border-0 bg-transparent p-0"
        >
          {bots.map((bot) => (
            <ToggleGroupItem key={bot.id} value={bot.id} className="px-2 text-[11px]">{bot.name}</ToggleGroupItem>
          ))}
        </ToggleGroup>
      </section>
    </SkillRow>
  );

  return (
    <div data-testid="skills-pane" className="flex flex-col gap-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <p className="max-w-md text-xs leading-relaxed text-fg-muted">{t("skills.paneHint")}</p>
        <Button variant="outline" size="sm" type="button" disabled={disabled} onClick={() => setAdding(true)}>
          <Plus className="h-3.5 w-3.5" />
          {t("skills.add")}
        </Button>
      </div>
      {found?.old_plugins_stuck && (
        <Alert variant="warn">
          <Warning className="h-4 w-4" />
          <AlertDescription>{t("skills.oldPlugins")}</AlertDescription>
        </Alert>
      )}
      {problem && <p className="text-[11px] text-status-danger [overflow-wrap:anywhere]">{t("skills.loadFailed")}: {problem}</p>}
      {!found && !problem && <Skeleton className="h-24" />}
      {found && shown.length === 0 && <p className="rounded-lg border border-dashed border-border px-3 py-6 text-center text-xs leading-relaxed text-fg-subtle">{t("skills.none")}</p>}
      {shown.length > 0 && <div className="flex flex-col gap-1.5">{shown.map(row)}</div>}
      <Fold title={t("skills.otherTools")} items={units.filter((u) => u.origin !== "library" && !used(u))} filterLabel={t("skills.filter")}>
        {(some) => some.map(row)}
      </Fold>
      <AddSkill
        open={adding || update !== null}
        token={token}
        update={update}
        elsewhere={found?.in_claude_code ?? []}
        onOpenChange={(open) => {
          if (open) return;
          setAdding(false);
          setUpdate(null);
        }}
        onAdded={changed}
      />
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("skills.removeTitle", { name: removing?.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>
              {removing && used(removing) ? t("skills.removeUsed", { bots: removing.global ? t("skills.allBots") : names(removing) }) : t("skills.removeUnused")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {removing && removing.with_data.length > 0 && (
            <Label className="flex items-start gap-2 text-xs font-normal leading-relaxed text-fg-muted">
              <Checkbox checked={withData} onCheckedChange={(on) => setWithData(on === true)} className="mt-0.5" />
              {t("skills.removeData", { bots: bots.filter((b) => removing.with_data.includes(b.id)).map((b) => b.name).join(t("skills.comma")) })}
            </Label>
          )}
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => removing && void act(() => removeSkill(token, removing.id, withData))}>{t("skills.remove")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
