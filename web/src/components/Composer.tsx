import { useEffect, useState } from "react";
import {
  ArrowRight,
  CaretDown,
  CaretRight,
  GitBranch,
  Lock,
  ShieldCheck,
  TerminalWindow,
} from "@phosphor-icons/react";
import type {
  CreateTaskBody,
  DriverChoice,
  SandboxChoice,
  ViewsSnapshot,
} from "@/lib/types";
import { getAllWorkItemsList } from "@/lib/selectors";
import {
  cn,
  deriveTitle,
  parseArgs,
  READONLY_TOOLTIP,
  shortRef,
} from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Badge } from "@/components/ui/badge";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";

interface ComposerProps {
  views: ViewsSnapshot | null;
  hasToken: boolean;
  busy: boolean;
  initialDependsOn?: number[];
  onSubmit: (body: CreateTaskBody) => Promise<void>;
}

export function Composer({
  views,
  hasToken,
  busy,
  initialDependsOn = [],
  onSubmit,
}: ComposerProps) {
  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [driver, setDriver] = useState<DriverChoice>("claude");
  const [sandbox, setSandbox] = useState<SandboxChoice>("native");
  const [advancedOpen, setAdvancedOpen] = useState(
    initialDependsOn.length > 0,
  );
  const [verifyProgram, setVerifyProgram] = useState("");
  const [verifyArgs, setVerifyArgs] = useState("");
  const [dependsOn, setDependsOn] = useState<number[]>(initialDependsOn);

  useEffect(() => {
    setDependsOn(initialDependsOn);
    if (initialDependsOn.length > 0) {
      setAdvancedOpen(true);
    }
  }, [initialDependsOn]);

  const workItems = getAllWorkItemsList(views);
  const targetRef = views ? shortRef(views.default_target_ref) : "main";

  const toggleDep = (id: number) => {
    setDependsOn((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const handleSubmit = async () => {
    const trimmedPrompt = prompt.trim();
    if (!trimmedPrompt || !hasToken || busy) return;

    const finalTitle = title.trim() || deriveTitle(trimmedPrompt);
    const body: CreateTaskBody = {
      title: finalTitle,
      prompt: trimmedPrompt,
      driver: driver === "compare" ? "claude" : driver,
      drivers: driver === "compare" ? ["claude", "codex"] : undefined,
      best_of_n: driver === "compare" ? 2 : 1,
      sandbox_tier: sandbox,
      depends_on: dependsOn.length > 0 ? dependsOn : undefined,
      verify_recipe: verifyProgram.trim()
        ? {
            program: verifyProgram.trim(),
            args: parseArgs(verifyArgs),
          }
        : null,
    };

    await onSubmit(body);
    setTitle("");
    setPrompt("");
    setVerifyProgram("");
    setVerifyArgs("");
    setDependsOn([]);
  };

  return (
    <div className="flex h-full w-full items-center justify-center overflow-y-auto thin-scroll p-6">
      <div className="w-full max-w-2xl flex flex-col gap-5">
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2 text-[11px] font-medium text-fg-muted">
            <GitBranch className="h-3.5 w-3.5" />
            <span className="font-mono">{targetRef}</span>
            <span className="text-fg-subtle">/</span>
            <span>Isolated worktree execution</span>
          </div>
          <h1 className="text-xl font-semibold tracking-tight text-fg">
            Start a new task
          </h1>
          <p className="text-xs text-fg-muted">
            Describe the change. TOMO runs each agent inside an isolated git
            worktree with verification and arbiter review before merge.
          </p>
        </div>

        <div className="rounded-xl border border-border-strong bg-bg-surface shadow-panel overflow-hidden">
          <div className="border-b border-border px-4 py-2.5">
            <Input
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="Title (optional, derived from prompt if blank)"
              className="border-transparent bg-transparent px-0 text-xs font-medium focus-visible:ring-0 focus-visible:border-transparent"
              aria-label="Task title"
            />
          </div>

          <div className="px-4 py-3">
            <Textarea
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder="Describe the implementation, constraints, and acceptance criteria..."
              className="min-h-[132px] border-transparent bg-transparent px-0 py-0 text-[13px] leading-relaxed focus-visible:ring-0 focus-visible:border-transparent"
              aria-label="Task prompt"
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                  e.preventDefault();
                  void handleSubmit();
                }
              }}
            />
          </div>

          {/* Inline control row */}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border bg-bg-base/50 px-4 py-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <div className="w-[190px]">
                <Select
                  value={driver}
                  onValueChange={(v) => setDriver(v as DriverChoice)}
                >
                  <SelectTrigger aria-label="Driver">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="claude">Claude</SelectItem>
                    <SelectItem value="codex">Codex</SelectItem>
                    <SelectItem value="compare">
                      Compare: Claude + Codex
                    </SelectItem>
                    <SelectItem value="mock">Mock</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              <div className="w-[120px]">
                <Select
                  value={sandbox}
                  onValueChange={(v) => setSandbox(v as SandboxChoice)}
                >
                  <SelectTrigger aria-label="Sandbox tier">
                    <ShieldCheck className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="native">Native</SelectItem>
                    <SelectItem value="local">Local</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="flex items-center gap-2">
              <span className="hidden sm:inline font-mono text-[10px] text-fg-subtle">
                ⌘↵ to run
              </span>
              <Tip label={!hasToken ? READONLY_TOOLTIP : undefined}>
                <span>
                  <Button
                    variant="default"
                    disabled={!hasToken || !prompt.trim() || busy}
                    onClick={() => void handleSubmit()}
                  >
                    {!hasToken ? (
                      <Lock className="h-3.5 w-3.5" />
                    ) : (
                      <ArrowRight className="h-3.5 w-3.5" weight="bold" />
                    )}
                    {busy
                      ? "Launching..."
                      : driver === "compare"
                        ? "Compare Run"
                        : "Start Task"}
                  </Button>
                </span>
              </Tip>
            </div>
          </div>

          {/* Collapsible Advanced */}
          <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
            <div className="border-t border-border px-4 py-2">
              <CollapsibleTrigger asChild>
                <button
                  type="button"
                  className="flex w-full items-center justify-between text-[11px] font-medium text-fg-muted hover:text-fg"
                >
                  <span className="flex items-center gap-1.5">
                    {advancedOpen ? (
                      <CaretDown className="h-3.5 w-3.5" />
                    ) : (
                      <CaretRight className="h-3.5 w-3.5" />
                    )}
                    Advanced options
                  </span>
                  <span className="flex items-center gap-1.5">
                    {verifyProgram.trim() && (
                      <Badge variant="info">verify recipe</Badge>
                    )}
                    {dependsOn.length > 0 && (
                      <Badge variant="accent">
                        {dependsOn.length} dep{dependsOn.length === 1 ? "" : "s"}
                      </Badge>
                    )}
                  </span>
                </button>
              </CollapsibleTrigger>

              <CollapsibleContent className="pt-3 pb-1 flex flex-col gap-3">
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="verify-program"
                      className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted"
                    >
                      <TerminalWindow className="h-3.5 w-3.5" />
                      Verify executable
                    </label>
                    <Input
                      id="verify-program"
                      value={verifyProgram}
                      onChange={(e) => setVerifyProgram(e.target.value)}
                      placeholder="cargo"
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="verify-args"
                      className="text-[11px] font-medium text-fg-muted"
                    >
                      Verify arguments
                    </label>
                    <Input
                      id="verify-args"
                      value={verifyArgs}
                      onChange={(e) => setVerifyArgs(e.target.value)}
                      placeholder="test --workspace"
                      className="font-mono"
                    />
                  </div>
                </div>

                {workItems.length > 0 && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-[11px] font-medium text-fg-muted">
                      Depends on existing WorkItems
                    </div>
                    <div className="flex flex-wrap gap-1.5 max-h-28 overflow-y-auto thin-scroll">
                      {workItems.map((wi) => {
                        const selected = dependsOn.includes(wi.id);
                        return (
                          <button
                            key={wi.id}
                            type="button"
                            onClick={() => toggleDep(wi.id)}
                            className={cn(
                              "inline-flex items-center gap-1.5 rounded-md border px-2 py-1 text-[11px] transition-colors",
                              selected
                                ? "border-accent bg-accent-soft text-accent"
                                : "border-border bg-bg-elevated text-fg-muted hover:text-fg hover:border-border-strong",
                            )}
                          >
                            <span className="font-mono">#{wi.id}</span>
                            <span className="max-w-[160px] truncate">
                              {wi.title}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </CollapsibleContent>
            </div>
          </Collapsible>
        </div>
      </div>
    </div>
  );
}
