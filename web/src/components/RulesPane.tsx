import { useCallback, useEffect, useState } from "react";
import { Fingerprint, Trash, UsersThree } from "@phosphor-icons/react";
import { toast } from "sonner";
import type {
  ActionPredicate,
  ArbiterCommandBody,
  RuleBots,
  RulesPageData,
  UntrustedMemoryFile,
} from "@/lib/types";
import {
  deleteUntrustedMemories,
  getRulesPage,
  listUntrustedMemories,
  sendCommand,
} from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { humanizeActionClass, humanizeAuthorizationError } from "@/lib/humanize";
import { AutonomySwitches } from "@/components/AutonomySwitches";
import { PreferencesSection } from "@/components/PreferencesSection";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";

interface RulesPaneProps {
  token: string | null;
  hasToken: boolean;
  botName: (botId: string) => string;
}

/** Rules page. Standing rules and soft preferences remain clearly separated sibling sections. */
export function RulesPane(props: RulesPaneProps) {
  return (
    <div className="flex flex-col gap-8">
      <RulesSection {...props} />
      <Separator />
      <PreferencesSection
        token={props.token}
        hasToken={props.hasToken}
        botName={props.botName}
      />
      <Separator />
      <UntrustedMemoryCleanupSection
        token={props.token}
        hasToken={props.hasToken}
      />
    </div>
  );
}

function UntrustedMemoryCleanupSection({
  token,
  hasToken,
}: {
  token: string | null;
  hasToken: boolean;
}) {
  const { t } = useI18n();
  const [botId, setBotId] = useState("bot-arch");
  const [files, setFiles] = useState<UntrustedMemoryFile[]>([]);
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const loadFiles = useCallback(async () => {
    const id = botId.trim();
    if (!id || !hasToken) return;
    setBusy(true);
    setLoadError(null);
    try {
      const res = await listUntrustedMemories(token, null, id);
      setFiles(res.files ?? []);
      setSelected({});
    } catch (err) {
      setFiles([]);
      setLoadError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [token, hasToken, botId]);

  const handleDelete = async () => {
    const picked = files
      .map((f) => f.rel_path)
      .filter((p) => Boolean(selected[p]));
    if (picked.length === 0 || !hasToken) return;
    setBusy(true);
    try {
      await deleteUntrustedMemories(token, null, botId.trim(), picked);
      toast.success(t("memoryCleanup.deleted"));
      await loadFiles();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <h3 className="text-xs font-semibold text-fg">
          {t("memoryCleanup.title")}
        </h3>
        <p className="text-[11px] leading-snug text-fg-muted">
          {t("memoryCleanup.description")}
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Input
          value={botId}
          onChange={(e) => setBotId(e.target.value)}
          placeholder={t("memoryCleanup.selectBot")}
          className="h-8 w-48 text-xs"
        />
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!hasToken || busy || !botId.trim()}
          onClick={() => void loadFiles()}
        >
          {t("memoryCleanup.refresh")}
        </Button>
        {files.length > 0 && (
          <Button
            type="button"
            variant="danger"
            size="sm"
            disabled={
              !hasToken ||
              busy ||
              !files.some((f) => Boolean(selected[f.rel_path]))
            }
            onClick={() => void handleDelete()}
          >
            <Trash className="h-3.5 w-3.5" />
            {t("memoryCleanup.delete")}
          </Button>
        )}
      </div>
      {loadError ? (
        <Alert variant="danger">
          <AlertDescription>{loadError}</AlertDescription>
        </Alert>
      ) : files.length === 0 ? (
        <p className="text-xs text-fg-subtle">{t("memoryCleanup.empty")}</p>
      ) : (
        <div className="flex flex-col gap-2">
          {files.map((file) => (
            <Card key={file.rel_path}>
              <CardContent className="flex items-start gap-2.5 p-3">
                <Checkbox
                  checked={Boolean(selected[file.rel_path])}
                  onCheckedChange={(checked) =>
                    setSelected((prev) => ({
                      ...prev,
                      [file.rel_path]: checked === true,
                    }))
                  }
                />
                <div className="min-w-0 flex-1 text-[11px]">
                  <div className="flex items-center gap-2">
                    <span className="truncate font-mono font-medium text-fg">
                      {file.rel_path}
                    </span>
                    <Badge variant="warn">{file.bytes} B</Badge>
                  </div>
                  {file.preview && (
                    <p className="mt-1 line-clamp-2 text-fg-muted">
                      {file.preview}
                    </p>
                  )}
                </div>
              </CardContent>
            </Card>
          ))}
        </div>
      )}
    </section>
  );
}

/** Standing rules, grants that still work, and what a rule can be made from. */
function RulesSection({ token, hasToken, botName }: RulesPaneProps) {
  const { t, locale } = useI18n();
  const [data, setData] = useState<RulesPageData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(
    async (signal?: AbortSignal) => {
      if (!hasToken) return;
      try {
        const next = await getRulesPage(token, undefined, signal);
        if (signal?.aborted) return;
        setData(next);
        setError(null);
      } catch (err) {
        if (!signal?.aborted) setError(humanizeAuthorizationError(t, err));
      }
    },
    [token, hasToken, t],
  );

  useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  const run = async (
    key: string,
    body: ArbiterCommandBody,
    done: TranslationKey,
  ) => {
    setBusy(key);
    try {
      await sendCommand(token, body);
      toast.success(t(done));
    } catch (err) {
      toast.error(t("rules.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const create = (
    key: string,
    predicate: ActionPredicate,
    bots: RuleBots,
    replaces?: number,
  ) =>
    data &&
    void run(
      key,
      {
        kind: "CreateStandingRule",
        expected_revision: data.policy_revision,
        predicate,
        bots,
        ...(replaces === undefined ? {} : { replaces }),
      },
      "rules.toastCreated",
    );

  const time = (ms: number) => new Date(ms).toLocaleString(locale);
  const disabled = !hasToken || busy !== null;

  return (
    <section
      aria-labelledby="rules-heading"
      data-testid="rules-section"
      className="flex flex-col gap-5"
    >
      <div className="flex flex-col gap-1">
        <div className="flex items-center gap-2">
          <h3 id="rules-heading" className="text-xs font-semibold text-fg">
            {t("rules.title")}
          </h3>
          {data && (
            <Badge>
              {t("rules.count", { count: data.rules.length, max: data.max_rules })}
            </Badge>
          )}
        </div>
        <p className="text-[11px] leading-snug text-fg-muted">
          {t("rules.description")}
        </p>
      </div>

      {error && (
        <Alert variant="danger">
          <AlertDescription>{error}</AlertDescription>
        </Alert>
      )}
      {hasToken && !data && !error && <Skeleton className="h-24 w-full" />}
      {data && !data.presence_available && (
        <Alert variant="warn">
          <Fingerprint className="h-4 w-4 shrink-0" />
          <AlertDescription>{t("rules.presenceUnavailable")}</AlertDescription>
        </Alert>
      )}

      {data && (
        <>
          {data.policy && (
            <AutonomySwitches
              token={token}
              hasToken={hasToken}
              policyRevision={data.policy_revision}
              policy={{
                host_cap_bits: data.policy.host_cap_bits,
                auto_continue: Boolean(data.policy.auto_continue),
                auto_complete_noncode: Boolean(data.policy.auto_complete_noncode),
                auto_merge: data.policy.auto_merge ?? { kind: "Off" },
                protected_branches: data.policy.protected_branches,
                presence_available: data.policy.presence_available,
              }}
              onChanged={load}
            />
          )}

          {data.rules.length === 0 ? (
            <p className="text-xs text-fg-subtle">{t("rules.empty")}</p>
          ) : (
            <div className="flex flex-col gap-2">
              {data.rules.map((rule) => {
                const { bots } = rule.scope;
                return (
                  <RuleRow
                    key={rule.rule_id}
                    predicate={rule.action_predicate}
                    meta={[
                      bots === "AllBots" ? t("rules.allBots") : botName(bots.One),
                      t("rules.uses", { count: rule.match_count }),
                      t("rules.created", { time: time(rule.created_at_ms) }),
                    ]}
                  >
                    {bots !== "AllBots" && (
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={disabled || !data.presence_available}
                        onClick={() =>
                          create(
                            `widen-${rule.rule_id}`,
                            rule.action_predicate,
                            "AllBots",
                            rule.rule_id,
                          )
                        }
                      >
                        <UsersThree className="h-3.5 w-3.5" />
                        {t("rules.makeAllBots")}
                      </Button>
                    )}
                    <RevokeButton
                      disabled={disabled}
                      onClick={() =>
                        void run(
                          `rule-${rule.rule_id}`,
                          { kind: "RevokeStandingRule", rule_id: rule.rule_id },
                          "rules.toastRevoked",
                        )
                      }
                    />
                  </RuleRow>
                );
              })}
            </div>
          )}

          {data.proposals.length > 0 && (
            <RuleGroup title={t("rules.proposalsTitle")}>
              {data.proposals.map((p) => (
                <RuleRow
                  key={p.request_id}
                  predicate={p.predicate}
                  meta={[botName(p.bot_id)]}
                >
                  <Button
                    variant="success"
                    size="sm"
                    disabled={
                      disabled ||
                      !p.predicate ||
                      (p.needs_presence && !data.presence_available)
                    }
                    onClick={() =>
                      void run(
                        `confirm-${p.request_id}`,
                        {
                          kind: "ConfirmRuleProposal",
                          request_id: p.request_id,
                          predicate_digest: p.predicate_digest,
                        },
                        "rules.toastCreated",
                      )
                    }
                  >
                    {p.needs_presence && <Fingerprint className="h-3.5 w-3.5" />}
                    {t("rules.confirm")}
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={disabled}
                    onClick={() =>
                      void run(
                        `decline-${p.request_id}`,
                        { kind: "RejectRuleProposal", request_id: p.request_id },
                        "rules.toastDeclined",
                      )
                    }
                  >
                    {t("rules.decline")}
                  </Button>
                </RuleRow>
              ))}
            </RuleGroup>
          )}

          {data.grants.length > 0 && (
            <RuleGroup title={t("rules.grantsTitle")}>
              {data.grants.map((grant) => (
                <Row
                  key={grant.grant_id}
                  title={humanizeActionClass(t, grant.action_class)}
                  detail={grant.target_pattern}
                  meta={[
                    t("rules.task", { id: grant.scope.work_item_id }),
                    t("rules.grantLeft", {
                      count: grant.remaining_uses,
                      time: time(grant.expires_at_ms),
                    }),
                  ]}
                >
                  <RevokeButton
                    disabled={disabled}
                    onClick={() =>
                      void run(
                        `grant-${grant.grant_id}`,
                        { kind: "RevokeScopedGrant", grant_id: grant.grant_id },
                        "rules.toastRevoked",
                      )
                    }
                  />
                </Row>
              ))}
            </RuleGroup>
          )}

          {data.candidates.length > 0 && (
            <RuleGroup
              title={t("rules.candidatesTitle")}
              description={t("rules.candidatesDesc")}
            >
              {data.candidates.map((c) => (
                <RuleRow
                  key={c.request_id}
                  predicate={c.predicate}
                  meta={[botName(c.bot_id)]}
                >
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={disabled || !data.presence_available}
                    onClick={() =>
                      create(`one-${c.request_id}`, c.predicate, {
                        One: c.bot_id,
                      })
                    }
                  >
                    {t("rules.createForBot")}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={disabled || !data.presence_available}
                    onClick={() =>
                      create(`all-${c.request_id}`, c.predicate, "AllBots")
                    }
                  >
                    {t("rules.createForAll")}
                  </Button>
                </RuleRow>
              ))}
            </RuleGroup>
          )}
        </>
      )}
    </section>
  );
}

function RuleGroup({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-col gap-2">
      <Separator />
      <h4 className="pt-2 text-[11px] font-medium text-fg-muted">{title}</h4>
      {description && (
        <p className="text-[11px] leading-snug text-fg-subtle">{description}</p>
      )}
      {children}
    </div>
  );
}

function RevokeButton({
  disabled,
  onClick,
}: {
  disabled: boolean;
  onClick: () => void;
}) {
  const { t } = useI18n();
  return (
    <Button variant="danger" size="sm" disabled={disabled} onClick={onClick}>
      <Trash className="h-3.5 w-3.5" />
      {t("rules.revoke")}
    </Button>
  );
}

function RuleRow({
  predicate,
  meta,
  children,
}: {
  predicate: ActionPredicate | null;
  meta: string[];
  children: React.ReactNode;
}) {
  const { t } = useI18n();
  if (!predicate) {
    return (
      <Row title={t("rules.invalid")} detail="" meta={meta}>
        {children}
      </Row>
    );
  }
  const what =
    predicate.argv_prefix.join(" ") ||
    predicate.target_pattern ||
    predicate.path_scope.join(", ");
  const files = predicate.entry_closure.map((e) => e.path).join(", ");
  return (
    <Row
      title={predicate.action_class
        .map((c) => humanizeActionClass(t, c))
        .join(", ")}
      detail={what}
      meta={files ? [...meta, t("rules.entryFiles", { files })] : meta}
    >
      {children}
    </Row>
  );
}

function Row({
  title,
  detail,
  meta,
  children,
}: {
  title: string;
  detail: string;
  meta: string[];
  children: React.ReactNode;
}) {
  return (
    <Card>
      <CardContent className="flex flex-col gap-2 p-3 min-[520px]:flex-row min-[520px]:items-center">
        <div className="flex min-w-0 flex-1 flex-col gap-1 text-[11px]">
          <span className="text-xs font-medium text-fg">{title}</span>
          {detail && (
            <span className="font-mono text-fg [overflow-wrap:anywhere]">
              {detail}
            </span>
          )}
          <span className="text-fg-subtle [overflow-wrap:anywhere]">
            {meta.join(" · ")}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">{children}</div>
      </CardContent>
    </Card>
  );
}
