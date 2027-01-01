import { createContext, useContext } from "react";
import type { ChatRun, ResultMark } from "@/lib/types";

/** A task whose result is shown: by its number in the chats, or by its number in a project. */
export interface ResultTarget {
  run?: number;
  repo?: string;
  item?: number;
  title: string;
  /** Changes when there may be something new to show. */
  version: string;
  /** Number of the file to show first. */
  file?: number;
}

export interface ResultsHost {
  shown: ResultTarget | null;
  /** Shows the result of a task at the right, or hides it when it is the one that is shown. */
  open: (target: ResultTarget) => void;
  /** Marks of the tasks of the open project, by work item. */
  marks: Record<string, ResultMark>;
  repo: string | null;
}

export const ResultsContext = createContext<ResultsHost>({
  shown: null,
  open: () => undefined,
  marks: {},
  repo: null,
});

export const useResults = () => useContext(ResultsContext);

export function runTarget(run: ChatRun, file?: number): ResultTarget {
  const files = (run.files ?? []).map((f) => `${f.name}${f.path ? "+" : ""}`).join("/");
  return {
    run: run.id,
    repo: run.device ? undefined : run.repo_path,
    item: run.device ? undefined : run.work_item_id,
    title: run.title,
    version: `${run.status} ${run.updated_at_ms} ${run.checked} ${run.undone} ${run.progress?.line.length} ${files}`,
    file,
  };
}

/** Whether two targets are the same task. A task of a chat is also one of its project. */
export function sameTask(a: ResultTarget | null, b: ResultTarget | null): boolean {
  if (!a || !b) return false;
  if (a.item !== undefined && b.item !== undefined) return a.item === b.item && a.repo === b.repo;
  return a.run !== undefined && a.run === b.run;
}

/** Text of a file. Old Chinese programs do not write UTF-8. */
export function decodeText(bytes: ArrayBuffer): string {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return new TextDecoder("gb18030").decode(bytes);
  }
}

export function toDataUrl(bytes: ArrayBuffer, type: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error ?? new Error("unreadable"));
    reader.readAsDataURL(new Blob([bytes], { type }));
  });
}

/** Rows of a CSV or TSV file. Quoted fields may contain separators, line breaks and quotes. */
export function parseTable(text: string, separator: string, maxRows: number): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  const source = text.replace(/^\uFEFF/, "");
  const endRow = () => {
    row.push(field);
    if (row.some((f) => f !== "")) rows.push(row);
    row = [];
    field = "";
  };
  for (let i = 0; i < source.length && rows.length < maxRows; i += 1) {
    const c = source[i];
    if (quoted) {
      if (c !== '"') field += c;
      else if (source[i + 1] === '"') {
        field += '"';
        i += 1;
      } else quoted = false;
    } else if (c === '"' && field === "") quoted = true;
    else if (c === separator) {
      row.push(field);
      field = "";
    } else if (c === "\n") endRow();
    else if (c !== "\r") field += c;
  }
  if (rows.length < maxRows && (field !== "" || row.length > 0)) endRow();
  return rows;
}

/** Output of a program without the codes that color it in a terminal. */
export function plainOutput(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/\u001b\[[0-9;?]*[A-Za-z]/g, "");
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let size = bytes / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size.toFixed(size < 10 ? 1 : 0)} ${units[unit]}`;
}
