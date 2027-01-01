import { Button } from "@/components/ui/button";
import { useMemo, useState } from "react";
import { FileCode, ShieldWarning } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from "@/components/ui/accordion";

interface DiffRow {
  kind: "meta" | "hunk" | "add" | "del" | "ctx";
  oldLine: number | null;
  newLine: number | null;
  text: string;
}

interface ParsedFileDiff {
  path: string;
  additions: number;
  deletions: number;
  rows: DiffRow[];
}

export function parseUnifiedDiff(raw: string): ParsedFileDiff[] {
  if (!raw || !raw.trim()) return [];
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const files: ParsedFileDiff[] = [];
  let current: ParsedFileDiff | null = null;
  let oldNum = 0;
  let newNum = 0;

  const ensureCurrent = (path: string): ParsedFileDiff => {
    const item: ParsedFileDiff = { path, additions: 0, deletions: 0, rows: [] };
    files.push(item);
    current = item;
    return item;
  };

  for (const line of lines) {
    if (line.startsWith("diff --git ")) {
      const m = line.match(/^diff --git a\/(.+?) b\/(.+)$/);
      const active = ensureCurrent(m ? m[2] : line.replace("diff --git ", ""));
      active.rows.push({ kind: "meta", oldLine: null, newLine: null, text: line });
      continue;
    }

    if (line.startsWith("+++ b/")) {
      const path = line.slice(6).trim();
      const active = current ?? ensureCurrent(path);
      if (path && path !== "/dev/null") {
        active.path = path;
      }
      active.rows.push({ kind: "meta", oldLine: null, newLine: null, text: line });
      continue;
    }

    if (
      line.startsWith("--- ") ||
      line.startsWith("index ") ||
      line.startsWith("new file mode") ||
      line.startsWith("deleted file mode") ||
      line.startsWith("similarity index") ||
      line.startsWith("rename from") ||
      line.startsWith("rename to")
    ) {
      const active = current ?? ensureCurrent("patch");
      active.rows.push({ kind: "meta", oldLine: null, newLine: null, text: line });
      continue;
    }

    if (line.startsWith("@@")) {
      const active = current ?? ensureCurrent("patch");
      const m = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
      oldNum = m ? parseInt(m[1], 10) : 0;
      newNum = m ? parseInt(m[2], 10) : 0;
      active.rows.push({ kind: "hunk", oldLine: null, newLine: null, text: line });
      continue;
    }

    const active = current ?? ensureCurrent("patch");

    if (line.startsWith("+")) {
      active.additions += 1;
      active.rows.push({
        kind: "add",
        oldLine: null,
        newLine: newNum || null,
        text: line,
      });
      if (newNum > 0) newNum += 1;
    } else if (line.startsWith("-")) {
      active.deletions += 1;
      active.rows.push({
        kind: "del",
        oldLine: oldNum || null,
        newLine: null,
        text: line,
      });
      if (oldNum > 0) oldNum += 1;
    } else if (line.startsWith(" ")) {
      active.rows.push({
        kind: "ctx",
        oldLine: oldNum || null,
        newLine: newNum || null,
        text: line,
      });
      if (oldNum > 0) oldNum += 1;
      if (newNum > 0) newNum += 1;
    } else if (line.length > 0) {
      active.rows.push({ kind: "meta", oldLine: null, newLine: null, text: line });
    }
  }

  return files;
}

export function DiffViewer({
  files,
  diffText,
  protectedPaths,
  sourceLabel,
  loading,
}: {
  files: string[];
  diffText: string;
  protectedPaths: string[];
  sourceLabel?: string;
  loading?: boolean;
}) {
  const { t } = useI18n();
  const [selectedFile, setSelectedFile] = useState<string>("__all__");
  const parsed = useMemo(() => parseUnifiedDiff(diffText), [diffText]);
  const protectedSet = useMemo(() => new Set(protectedPaths), [protectedPaths]);

  const allFiles = useMemo(() => {
    const set = new Set<string>(files);
    for (const f of parsed) {
      if (f.path && f.path !== "patch") set.add(f.path);
    }
    return Array.from(set).sort();
  }, [files, parsed]);

  const visibleSections = useMemo(() => {
    if (selectedFile === "__all__") return parsed;
    return parsed.filter((f) => f.path === selectedFile);
  }, [parsed, selectedFile]);

  const defaultOpenKeys = useMemo(
    () => visibleSections.map((s, idx) => `${s.path}-${idx}`),
    [visibleSections],
  );

  const statsMap = useMemo(() => {
    const m = new Map<string, { add: number; del: number }>();
    for (const f of parsed) {
      m.set(f.path, { add: f.additions, del: f.deletions });
    }
    return m;
  }, [parsed]);

  return (
    <div className="flex min-w-0 max-w-full flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="text-[11px] font-medium text-fg-muted">
            {allFiles.length === 1
              ? t("diff.fileChanged", { count: allFiles.length })
              : t("diff.filesChanged", { count: allFiles.length })}
          </span>
          {sourceLabel && <Badge variant="neutral">{sourceLabel}</Badge>}
        </div>
        {loading && (
          <span className="text-[11px] text-fg-subtle">
            {t("diff.refreshing")}
          </span>
        )}
      </div>

      {allFiles.length > 0 && (
        <div className="overflow-hidden rounded-md border border-border bg-bg-base">
          <Button variant="ghost"
            type="button"
            onClick={() => setSelectedFile("__all__")}
            className={cn(
              "h-auto justify-start whitespace-normal p-0 flex w-full items-center justify-between gap-2 border-b border-border px-2.5 py-1.5 text-left text-[11px] transition-colors",
              selectedFile === "__all__"
                ? "bg-bg-elevated font-medium text-fg"
                : "text-fg-muted hover:bg-bg-hover hover:text-fg",
            )}
          >
            <span>{t("diff.allFiles")}</span>
            <span className="font-mono text-[10px] text-fg-subtle">
              {allFiles.length}
            </span>
          </Button>
          <div className="max-h-40 divide-y divide-border/60 overflow-y-auto thin-scroll">
            {allFiles.map((filePath) => {
              const st = statsMap.get(filePath);
              const isProtected = protectedSet.has(filePath);
              return (
                <Button variant="ghost"
                  key={filePath}
                  type="button"
                  onClick={() => setSelectedFile(filePath)}
                  className={cn(
                    "h-auto justify-start whitespace-normal p-0 flex w-full items-center justify-between gap-2 px-2.5 py-1.5 text-left text-[11px] transition-colors",
                    selectedFile === filePath
                      ? "bg-accent-soft text-fg"
                      : "text-fg-muted hover:bg-bg-hover hover:text-fg",
                  )}
                >
                  <span className="flex min-w-0 items-center gap-1.5">
                    {isProtected ? (
                      <ShieldWarning className="h-3.5 w-3.5 shrink-0 text-status-warn" />
                    ) : (
                      <FileCode className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
                    )}
                    <span className="truncate font-mono">{filePath}</span>
                  </span>
                  {st && (st.add > 0 || st.del > 0) && (
                    <span className="flex shrink-0 items-center gap-1 font-mono text-[10px]">
                      <span className="text-status-ok">+{st.add}</span>
                      <span className="text-status-danger">-{st.del}</span>
                    </span>
                  )}
                </Button>
              );
            })}
          </div>
        </div>
      )}

      {visibleSections.length === 0 ? (
        <div className="rounded-md border border-border bg-bg-base p-4 text-center text-xs text-fg-subtle">
          {diffText.trim() ? t("diff.noMatch") : t("diff.noneYet")}
        </div>
      ) : (
        <Accordion
          key={`${selectedFile}-${defaultOpenKeys.length}`}
          type="multiple"
          defaultValue={defaultOpenKeys}
          className="flex flex-col gap-2.5"
        >
          {visibleSections.map((section, idx) => {
            const key = `${section.path}-${idx}`;
            return (
              <AccordionItem key={key} value={key}>
                <AccordionTrigger className="bg-bg-elevated px-2.5 py-1.5">
                  <div className="flex min-w-0 flex-1 items-center justify-between gap-2 pr-1">
                    <span className="min-w-0 flex-1 truncate font-mono text-[11px] font-medium text-fg">
                      {section.path}
                    </span>
                    <span className="flex shrink-0 items-center gap-1.5 whitespace-nowrap font-mono text-[10px]">
                      {protectedSet.has(section.path) && (
                        <Badge variant="warn">{t("diff.protectedBadge")}</Badge>
                      )}
                      <span className="text-status-ok">+{section.additions}</span>
                      <span className="text-status-danger">
                        -{section.deletions}
                      </span>
                    </span>
                  </div>
                </AccordionTrigger>
                <AccordionContent>
                  <div className="max-w-full min-w-0 overflow-x-auto border-t border-border thin-scroll">
                    <table className="w-full border-collapse font-mono text-[11px] leading-[1.5]">
                      <tbody>
                        {section.rows.map((row, rIdx) => (
                          <tr
                            key={rIdx}
                            className={cn(
                              row.kind === "add" && "diff-line-add",
                              row.kind === "del" && "diff-line-del",
                              row.kind === "hunk" && "diff-line-hunk",
                              row.kind === "meta" &&
                                "bg-bg-surface/60 text-fg-subtle",
                            )}
                          >
                            <td className="w-8 select-none px-1.5 text-right align-top text-[10px] text-fg-subtle/70">
                              {row.oldLine ?? ""}
                            </td>
                            <td className="w-8 select-none border-r border-border/50 px-1.5 text-right align-top text-[10px] text-fg-subtle/70">
                              {row.newLine ?? ""}
                            </td>
                            <td className="whitespace-pre px-2.5 align-top">
                              {row.text}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </AccordionContent>
              </AccordionItem>
            );
          })}
        </Accordion>
      )}
    </div>
  );
}
