export type MdTableAlign = "left" | "center" | "right" | null;

export type MdBlock =
  | { kind: "code"; lang: string; content: string }
  | { kind: "heading"; level: number; content: string }
  | { kind: "list"; ordered: boolean; start: number; items: string[] }
  | { kind: "quote"; blocks: MdBlock[] }
  | {
      kind: "table";
      headers: string[];
      alignments: MdTableAlign[];
      rows: string[][];
    }
  | { kind: "para"; content: string };

export type MdInline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong"; text: string }
  | { kind: "em"; text: string }
  | { kind: "link"; text: string; url: string };

/**
 * Linear-time fenced code opener parser (zero regex backtracking, R1-11).
 */
function matchFenceOpen(
  line: string,
): { indent: number; minTicks: number; lang: string } | null {
  let pos = 0;
  while (pos < line.length && (line[pos] === " " || line[pos] === "\t")) {
    pos += 1;
  }
  const indent = pos;
  while (pos < line.length && line[pos] === "`") {
    pos += 1;
  }
  const minTicks = pos - indent;
  if (minTicks < 3) return null;
  const rest = line.slice(pos);
  if (rest.includes("`")) return null;
  const trimmed = rest.trimStart();
  let langEnd = 0;
  while (
    langEnd < trimmed.length &&
    trimmed[langEnd] !== " " &&
    trimmed[langEnd] !== "\t"
  ) {
    langEnd += 1;
  }
  return { indent, minTicks, lang: trimmed.slice(0, langEnd) };
}

const HEADING_RE = /^[ \t]{0,3}(#{1,6})(?:[ \t]+([^\n]*))?$/;
const BULLET_RE = /^[ \t]*[-*+][ \t]+([^\n]*)$/;
const ORDERED_RE = /^[ \t]*(\d{1,9})[.)][ \t]+([^\n]*)$/;
const QUOTE_RE = /^[ \t]{0,3}>[ \t]?([^\n]*)$/;
const INDENTED_RE = /^(?: {2,}|\t)\S/;

const MAX_QUOTE_DEPTH = 6;

const TABLE_ALIGN_CELL_RE = /^:?-{1,}:?$/;

/**
 * Single-pass linear GFM table row splitter respecting inline backticks and escaped `\|`.
 */
function splitTableRow(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|") && !trimmed.endsWith("\\|")) {
    trimmed = trimmed.slice(0, -1);
  }
  const cells: string[] = [];
  let cur = "";
  let inCode = false;
  let codeTicks = 0;

  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (ch === "\\" && !inCode && trimmed[i + 1] === "|") {
      cur += "|";
      i += 1;
      continue;
    }
    if (ch === "`") {
      let ticks = 1;
      while (trimmed[i + ticks] === "`") ticks += 1;
      const run = trimmed.slice(i, i + ticks);
      if (!inCode) {
        inCode = true;
        codeTicks = ticks;
      } else if (ticks === codeTicks) {
        inCode = false;
        codeTicks = 0;
      }
      cur += run;
      i += ticks - 1;
      continue;
    }
    if (ch === "|" && !inCode) {
      cells.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  cells.push(cur.trim());
  return cells;
}

function parseTableAlignments(line: string): MdTableAlign[] | null {
  if (!line.includes("|")) return null;
  const cells = splitTableRow(line);
  if (cells.length === 0) return null;
  const aligns: MdTableAlign[] = [];
  for (const raw of cells) {
    const c = raw.trim();
    if (!TABLE_ALIGN_CELL_RE.test(c)) return null;
    if (c.startsWith(":") && c.endsWith(":")) aligns.push("center");
    else if (c.startsWith(":")) aligns.push("left");
    else if (c.endsWith(":")) aligns.push("right");
    else aligns.push(null);
  }
  return aligns;
}

function isTableStart(line: string, nextLine?: string): boolean {
  if (nextLine === undefined || !line.includes("|")) return false;
  const aligns = parseTableAlignments(nextLine);
  if (!aligns) return false;
  const headers = splitTableRow(line);
  return headers.length > 0 && headers.length === aligns.length;
}

function normalizeTableRow(cells: string[], colCount: number): string[] {
  if (cells.length === colCount) return cells;
  if (cells.length < colCount) {
    return [...cells, ...Array(colCount - cells.length).fill("")];
  }
  return cells.slice(0, colCount);
}

function startsBlock(line: string): boolean {
  return (
    matchFenceOpen(line) !== null ||
    HEADING_RE.test(line) ||
    BULLET_RE.test(line) ||
    ORDERED_RE.test(line) ||
    QUOTE_RE.test(line)
  );
}

/**
 * Every branch advances `i` by at least one line, so the loop always ends.
 * The paragraph branch is the fallback and takes its first line unconditionally.
 */
export function parseMarkdownBlocks(raw: string, depth = 0): MdBlock[] {
  const lines = raw.replace(/\r\n?/g, "\n").split("\n");
  const blocks: MdBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    if (!line.trim()) {
      i += 1;
      continue;
    }

    const fence = matchFenceOpen(line);
    if (fence) {
      const { indent, minTicks, lang } = fence;
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length) {
        const cur = lines[i];
        i += 1;
        const trimmed = cur.trim();
        if (trimmed.length >= minTicks && /^`+$/.test(trimmed)) break;
        const lead = cur.length - cur.trimStart().length;
        codeLines.push(cur.slice(Math.min(indent, lead)));
      }
      blocks.push({
        kind: "code",
        lang: lang || "text",
        content: codeLines.join("\n"),
      });
      continue;
    }

    const heading = line.match(HEADING_RE);
    if (heading) {
      const content = (heading[2] ?? "").trim();
      if (content) {
        blocks.push({ kind: "heading", level: heading[1].length, content });
      }
      i += 1;
      continue;
    }

    if (depth < MAX_QUOTE_DEPTH && QUOTE_RE.test(line)) {
      const quoted: string[] = [];
      while (i < lines.length) {
        const m = lines[i].match(QUOTE_RE);
        if (!m) break;
        quoted.push(m[1]);
        i += 1;
      }
      const inner = parseMarkdownBlocks(quoted.join("\n"), depth + 1);
      if (inner.length > 0) blocks.push({ kind: "quote", blocks: inner });
      continue;
    }

    const orderedStart = line.match(ORDERED_RE);
    if (orderedStart || BULLET_RE.test(line)) {
      const itemRe = orderedStart ? ORDERED_RE : BULLET_RE;
      const textGroup = orderedStart ? 2 : 1;
      const items: string[] = [];
      while (i < lines.length) {
        const m = lines[i].match(itemRe);
        if (m) {
          items.push(m[textGroup]);
        } else if (INDENTED_RE.test(lines[i]) && !startsBlock(lines[i])) {
          items[items.length - 1] += `\n${lines[i].trim()}`;
        } else {
          break;
        }
        i += 1;
      }
      blocks.push({
        kind: "list",
        ordered: Boolean(orderedStart),
        start: orderedStart ? Number(orderedStart[1]) : 1,
        items,
      });
      continue;
    }

    if (isTableStart(line, lines[i + 1])) {
      const headers = splitTableRow(line);
      const alignments = parseTableAlignments(lines[i + 1])!;
      const colCount = headers.length;
      const rows: string[][] = [];
      i += 2;
      while (i < lines.length) {
        const cur = lines[i];
        if (!cur.trim() || !cur.includes("|") || startsBlock(cur)) break;
        rows.push(normalizeTableRow(splitTableRow(cur), colCount));
        i += 1;
      }
      blocks.push({ kind: "table", headers, alignments, rows });
      continue;
    }

    const paraLines: string[] = [line];
    i += 1;
    while (
      i < lines.length &&
      lines[i].trim() &&
      !startsBlock(lines[i]) &&
      !isTableStart(lines[i], lines[i + 1])
    ) {
      paraLines.push(lines[i]);
      i += 1;
    }
    blocks.push({ kind: "para", content: paraLines.join("\n") });
  }

  return blocks;
}

// Bounded repeats keep unmatched markers from going quadratic on long input.
const INLINE_SOURCE = [
  "(?<code>`{3}[^`]+`{3}|`{2}(?:[^`]|`(?!`)){1,2000}`{2}|`[^`]+`)",
  "\\*\\*(?=\\S)(?<strong>(?:[^*]|\\*(?!\\*))+)\\*\\*",
  "!?\\[(?<label>[^\\[\\]\\n]+)\\]\\(\\s*<?(?<url>(?:[^\\s()<>]|\\([^\\s()]*\\))+)>?(?:\\s+\"[^\"\\n]*\")?\\s*\\)",
  "\\*(?=[^\\s*./])(?<star>[^*\\n]*[^\\s*/])\\*(?![\\w*])",
  "_(?=[^\\s_])(?<under>(?:[^_\\n]|_(?=\\w)){1,300})_(?!\\w)",
].join("|");

export function tokenizeInline(text: string): MdInline[] {
  const re = new RegExp(INLINE_SOURCE, "g");
  const out: MdInline[] = [];
  let last = 0;
  let m: RegExpExecArray | null;

  while ((m = re.exec(text)) !== null) {
    const g = m.groups ?? {};
    const em = g.star ?? g.under;
    // Leave snake_case, 2*3*4, globs and URL paths as plain text.
    if (
      em !== undefined &&
      m.index > 0 &&
      /[\w*/\\.]/.test(text[m.index - 1])
    ) {
      re.lastIndex = m.index + 1;
      continue;
    }
    if (m.index > last) {
      out.push({ kind: "text", text: text.slice(last, m.index) });
    }
    if (g.code !== undefined) {
      out.push({ kind: "code", text: g.code.replace(/^`+|`+$/g, "") });
    } else if (g.strong !== undefined) {
      out.push({ kind: "strong", text: g.strong });
    } else if (g.label !== undefined) {
      out.push({ kind: "link", text: g.label, url: g.url ?? "" });
    } else {
      out.push({ kind: "em", text: em ?? "" });
    }
    last = m.index + m[0].length;
  }

  if (last < text.length) {
    out.push({ kind: "text", text: text.slice(last) });
  }
  return out;
}

function inlineToPlain(text: string): string {
  return tokenizeInline(text)
    .map((tok) =>
      tok.kind === "text" || tok.kind === "code"
        ? tok.text
        : inlineToPlain(tok.text),
    )
    .join("");
}

function blocksToPlain(blocks: MdBlock[]): string {
  return blocks
    .map((block) => {
      switch (block.kind) {
        case "code":
          return block.content;
        case "list":
          return block.items.map(inlineToPlain).join(" ");
        case "quote":
          return blocksToPlain(block.blocks);
        case "table":
          return [
            ...block.headers.map(inlineToPlain),
            ...block.rows.flatMap((row) => row.map(inlineToPlain)),
          ]
            .filter(Boolean)
            .join(" ");
        default:
          return inlineToPlain(block.content);
      }
    })
    .join(" ");
}

/** Flattens markdown to one line of plain text for titles and previews. */
export function stripMarkdown(text: string): string {
  return blocksToPlain(parseMarkdownBlocks(text)).replace(/\s+/g, " ").trim();
}
