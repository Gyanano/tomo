import { useEffect, useState } from "react";
import { ArrowLeft, FolderOpen, SpinnerGap, Warning, WarningCircle } from "@phosphor-icons/react";
import { installSkill, lookAtSkill } from "@/lib/api";
import { sameService } from "@/lib/connectors";
import { isTauriRuntime, pickRepositoryFolder } from "@/lib/desktop";
import { useI18n, type TranslateFn, type TranslationKey } from "@/lib/i18n";
import type { Connection, SkillContent, SkillLook, SkillOffer } from "@/lib/types";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { toast } from "@/components/ui/sonner";

export const words = (err: unknown) => (err instanceof Error ? err.message : String(err));

const PROBLEMS: Record<string, TranslationKey> = {
  bad_name: "skills.badName",
  no_skill_here: "skills.noSkillHere",
  nothing_usable: "skills.nothingUsable",
  too_large: "skills.tooLarge",
  no_such_folder: "skills.noSuchFolder",
  not_a_source: "skills.notASource",
  fetch_failed: "skills.fetchFailed",
  name_taken: "skills.nameTaken",
};

/** What went wrong with a skill, in the words of the user. */
export function skillProblem(t: TranslateFn, err: unknown): string {
  const [, code, detail] = /^(\w+)(?:: ([\s\S]*))?$/.exec(words(err)) ?? [];
  const key = code && PROBLEMS[code];
  return key ? t(key, { detail: detail ?? "" }) : words(err);
}

/** Programs, skills and parts without effect. Shown before and after adding. */
export function SkillContents({ skill, strict, connections, onSignIn, onApprove }: {
  skill: SkillContent;
  strict?: boolean;
  connections?: Connection[];
  /** Signs in to a service. Without it the skill is not added yet. */
  onSignIn?: (service: { name: string; url: string }) => void;
  onApprove?: () => void;
}) {
  const { t } = useI18n();
  const waits = !strict && skill.servers.some((s) => !s.approved);
  return (
    <div className="flex min-w-0 flex-col gap-3 text-[11px]">
      {skill.lacks_packages && (
        <Alert variant="warn">
          <Warning className="h-4 w-4" />
          <AlertDescription className="[overflow-wrap:anywhere]">
            {t(strict ? "skills.lacksPackagesLater" : "skills.lacksPackages", { folder: skill.lacks_packages })}
          </AlertDescription>
        </Alert>
      )}
      {skill.servers.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1.5">
          <h4 className="font-medium text-fg">{t(strict ? "skills.willRun" : "skills.runs")}</h4>
          {skill.servers.map((server) => (
            <div key={server.name} className="min-w-0 rounded-md border border-border bg-bg-base px-2.5 py-1.5">
              <p className="font-medium text-fg">{server.name}</p>
              <p className="font-mono text-[10px] text-fg-muted [overflow-wrap:anywhere]">{server.runs}</p>
              {server.signs_in && !onSignIn && <p className="mt-0.5 text-fg-muted">{t("skills.signsInLater")}</p>}
              {server.signs_in && onSignIn && (connections?.some((c) => !c.sign_in_again && sameService(c.url, server.runs)) ? (
                <p className="mt-0.5 text-status-ok">{t("skills.signedIn")}</p>
              ) : (
                <div className="mt-1 flex items-center justify-between gap-2">
                  <p className="text-status-warn">{t("skills.signsIn")}</p>
                  <Button variant="outline" size="sm" type="button" onClick={() => onSignIn({ name: server.name, url: server.runs })}>
                    {t("skills.signIn")}
                  </Button>
                </div>
              ))}
              {server.needs.length > 0 && (
                <p className="mt-0.5 text-status-warn">{t("skills.needs", { list: server.needs.join(", ") })}</p>
              )}
            </div>
          ))}
          {waits && onApprove && (
            <div className="flex items-center justify-between gap-2">
              <p className="text-status-warn">{t("skills.notApproved")}</p>
              <Button variant="outline" size="sm" type="button" onClick={onApprove} className="shrink-0">
                {t("skills.approve")}
              </Button>
            </div>
          )}
        </section>
      )}
      {skill.skills.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1">
          <h4 className="font-medium text-fg">{t("skills.count", { count: skill.skills.length })}</h4>
          <ul className="flex max-h-44 flex-col gap-1 overflow-y-auto pr-1 thin-scroll">
            {skill.skills.map((one) => (
              <li key={one.name} className="min-w-0 leading-snug">
                <span className="font-mono text-fg">{one.name}</span>
                {one.description && <span className="text-fg-muted"> {one.description}</span>}
              </li>
            ))}
          </ul>
        </section>
      )}
      {skill.ignored.length > 0 && (
        <p className="text-fg-subtle">{t("skills.ignored", { list: skill.ignored.join(", ") })}</p>
      )}
    </div>
  );
}

/** A source that is opened at once, as for an update. */
export interface SkillSource {
  source: string;
  path: string;
}

export function AddSkill({ open, token, bot, elsewhere, update, onOpenChange, onAdded }: {
  open: boolean;
  token: string | null;
  /** Bot that gets the skill at once. */
  bot?: { id: string; name: string };
  /** What the user has in Claude Code. */
  elsewhere: SkillOffer[];
  /** A newer version that the user has to look at. */
  update?: { look: SkillLook; from: SkillSource } | null;
  onOpenChange: (open: boolean) => void;
  onAdded: () => void;
}) {
  const { t } = useI18n();
  const [source, setSource] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const [offers, setOffers] = useState<SkillOffer[] | null>(null);
  const [filter, setFilter] = useState("");
  const [seen, setSeen] = useState<{ look: SkillLook; from: SkillSource } | null>(null);
  useEffect(() => {
    if (!open) return;
    setSource("");
    setProblem("");
    setOffers(null);
    setFilter("");
    setSeen(update ?? null);
  }, [open, update]);

  const look = async (from: SkillSource) => {
    if (!from.source.trim()) return;
    setBusy(true);
    setProblem("");
    try {
      const found = await lookAtSkill(token, from);
      if (found.skill) setSeen({ look: found, from: { source: from.source, path: found.offers[0]?.path ?? from.path } });
      else {
        setFilter("");
        setOffers(found.offers);
      }
    } catch (err) {
      setProblem(skillProblem(t, err));
    } finally {
      setBusy(false);
    }
  };
  const install = async () => {
    if (!seen) return;
    setBusy(true);
    setProblem("");
    try {
      await installSkill(token, seen.from, bot?.id);
      toast.success(t(update ? "skills.updated" : "skills.added", { name: seen.look.skill?.name ?? "" }));
      onAdded();
      onOpenChange(false);
    } catch (err) {
      setProblem(skillProblem(t, err));
    } finally {
      setBusy(false);
    }
  };
  const pick = async () => {
    const folder = await pickRepositoryFolder();
    if (!folder) return;
    setSource(folder);
    await look({ source: folder, path: "" });
  };
  const all = offers ?? elsewhere;
  const wanted = filter.trim().toLowerCase();
  const list = all.filter((o) => `${o.name} ${o.description}`.toLowerCase().includes(wanted));
  const skill = seen?.look.skill;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[min(640px,calc(100vh-3rem))] max-w-lg flex-col">
        <DialogHeader>
          <DialogTitle>{skill ? skill.name : t("skills.add")}</DialogTitle>
          <DialogDescription className="line-clamp-4">{skill ? skill.description || t("skills.noDescription") : t("skills.addHint")}</DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 py-4 thin-scroll">
          {seen && skill ? (
            <>
              <SkillContents skill={skill} strict />
              <p className="text-[11px] leading-relaxed text-fg-muted">
                {update ? t("skills.updateAsks") : bot ? t("skills.goesToBot", { name: bot.name }) : t("skills.goesToLibrary")}
                {!seen.look.sandbox && ` ${t("skills.noSandbox")}`}
              </p>
            </>
          ) : (
            <>
              <div className="flex gap-2">
                <Input
                  autoFocus
                  value={source}
                  disabled={busy}
                  onChange={(e) => setSource(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing) void look({ source, path: "" });
                  }}
                  placeholder={t("skills.sourcePlaceholder")}
                  aria-label={t("skills.source")}
                  className="h-8 min-w-0 flex-1 text-xs"
                />
                {isTauriRuntime() && (
                  <Button variant="outline" size="icon-sm" type="button" disabled={busy} onClick={() => void pick()} aria-label={t("skills.pickFolder")} className="h-8 w-8">
                    <FolderOpen className="h-3.5 w-3.5" />
                  </Button>
                )}
                <Button type="button" disabled={busy || !source.trim()} onClick={() => void look({ source, path: "" })}>
                  {busy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
                  {t("skills.look")}
                </Button>
              </div>
              {all.length > 0 && (
                <section className="flex min-w-0 flex-col gap-1">
                  <h3 className="text-[11px] font-medium text-fg-muted">{t(offers ? "skills.offers" : "skills.elsewhere")}</h3>
                  {all.length > 8 && (
                    <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder={t("skills.filter")} aria-label={t("skills.filter")} className="my-1 h-8 text-xs" />
                  )}
                  {list.length === 0 && <p className="px-2.5 py-3 text-[11px] text-fg-subtle">{t("skills.noMatch")}</p>}
                  {list.map((offer) => (
                    <Button
                      key={`${offer.source}#${offer.path}#${offer.name}`}
                      variant="ghost"
                      type="button"
                      disabled={busy}
                      onClick={() => void look(offer)}
                      className="h-auto w-full flex-col items-start gap-0.5 whitespace-normal px-2.5 py-2 text-left font-normal"
                    >
                      <span className="text-xs font-medium text-fg">{offer.name}</span>
                      {offer.description && <span className="line-clamp-2 text-[11px] text-fg-muted">{offer.description}</span>}
                    </Button>
                  ))}
                </section>
              )}
            </>
          )}
          {problem && (
            <Alert variant="danger">
              <WarningCircle className="h-4 w-4" />
              <AlertDescription className="[overflow-wrap:anywhere]">{problem}</AlertDescription>
            </Alert>
          )}
        </div>
        {(seen || offers) && (
          <DialogFooter>
            {!update && (
              <Button variant="ghost" type="button" disabled={busy} onClick={() => (seen ? setSeen(null) : setOffers(null))} className="mr-auto">
                <ArrowLeft className="h-3.5 w-3.5" />
                {t("skills.back")}
              </Button>
            )}
            {seen && (
              <Button variant="default" type="button" disabled={busy} onClick={() => void install()}>
                {busy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
                {t(seen.look.installed ? "skills.replace" : "skills.install")}
              </Button>
            )}
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  );
}
