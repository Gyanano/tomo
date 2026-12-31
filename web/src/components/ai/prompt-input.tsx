import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  type ClipboardEvent,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type TextareaHTMLAttributes,
} from "react";
import {
  ArrowUp,
  Lock,
  SpinnerGap,
  Stop,
  WarningCircle,
} from "@phosphor-icons/react";
import { cn, isImeKey } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { useCaretFollow } from "@/components/ai/use-caret-follow";

export type PromptSubmitStatus = "ready" | "submitted" | "streaming" | "error";

export type ComposerTokenKind = "mention" | "att" | "skill" | "mcp";

export interface ComposerTokenMeta {
  label: string;
  clickable?: boolean;
  removable?: boolean;
  tone?: "mention" | "image" | "video" | "file" | "skill" | "mcp";
}

export interface PromptInputRichEditorHandle {
  focus: () => void;
  insertTokenAtCaret: (tokenStr: string) => void;
  removeToken: (kind: ComposerTokenKind, id: string) => boolean;
  replaceMentionTriggerWithToken: (tokenStr: string) => void;
  replaceSlashTriggerWithToken: (tokenStr: string) => void;
}

const TOKEN_RE = /\[\[tomo-(mention|att|skill|mcp):([^\]]+)\]\]/g;
const SINGLE_TOKEN_RE = /^\[\[tomo-(mention|att|skill|mcp):([^\]]+)\]\]$/;

export function encodeMentionToken(botId: string): string {
  return `[[tomo-mention:${botId}]]`;
}

export function encodeAttachmentToken(attId: string): string {
  return `[[tomo-att:${attId}]]`;
}

export function encodeSkillToken(skillName: string): string {
  return `[[tomo-skill:${skillName}]]`;
}

export function encodeMcpToken(mcpId: string): string {
  return `[[tomo-mcp:${mcpId}]]`;
}

export function extractAttachmentTokenIds(text: string): Set<string> {
  const out = new Set<string>();
  TOKEN_RE.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = TOKEN_RE.exec(text)) !== null) {
    if (m[1] === "att") out.add(m[2]);
  }
  return out;
}

export function stripAttachmentTokens(text: string, attId: string): string {
  const escaped = attId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const re = new RegExp(`\\[\\[tomo-att:${escaped}\\]\\][ \\t]?`, "g");
  return text.replace(re, "").replace(/[ \t]{2,}/g, (s) => (s.length > 2 ? " " : s));
}

export function expandComposerTokens(
  text: string,
  resolve: (kind: ComposerTokenKind, id: string) => string,
): string {
  TOKEN_RE.lastIndex = 0;
  return text.replace(TOKEN_RE, (_full, kind: ComposerTokenKind, id: string) =>
    resolve(kind, id),
  );
}

function createTokenElement(
  kind: ComposerTokenKind,
  id: string,
  meta: ComposerTokenMeta,
  onClickToken?: (kind: ComposerTokenKind, id: string) => void,
): HTMLSpanElement {
  const pill = document.createElement("span");
  pill.setAttribute("contenteditable", "false");
  pill.dataset.composerToken = `${kind}:${id}`;
  pill.dataset.tokenKind = kind;
  pill.dataset.tokenId = id;

  const toneClass =
    meta.tone === "mention"
      ? "border-border-strong bg-bg-elevated text-fg"
      : meta.tone === "skill" || meta.tone === "mcp"
        ? "border-accent/40 bg-accent-soft text-fg"
        : meta.tone === "image"
          ? "border-status-info/40 bg-status-info-soft text-fg"
          : meta.tone === "video"
            ? "border-status-warn/40 bg-status-warn-soft text-fg"
            : "border-border-strong bg-bg-elevated text-fg-muted";

  pill.className = cn(
    "mx-0.5 inline-flex select-none items-center gap-1 rounded-full border px-2 py-0.5 align-middle text-xs font-medium leading-tight transition-colors",
    toneClass,
    meta.clickable && "cursor-pointer hover:border-ring/70",
  );

  const labelSpan = document.createElement("span");
  labelSpan.className = "max-w-[180px] truncate";
  labelSpan.textContent = meta.label;
  pill.appendChild(labelSpan);

  if (meta.clickable && onClickToken) {
    pill.setAttribute("role", "button");
    pill.setAttribute("tabindex", "-1");
    pill.addEventListener("mousedown", (e) => {
      e.preventDefault();
    });
    pill.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      onClickToken(kind, id);
    });
  }

  return pill;
}

function cleanupHollowTokens(root: HTMLElement): Array<{ kind: ComposerTokenKind; id: string }> {
  const removed: Array<{ kind: ComposerTokenKind; id: string }> = [];
  const pills = Array.from(root.querySelectorAll<HTMLElement>("[data-token-kind][data-token-id]"));
  for (const pill of pills) {
    if ((pill.textContent ?? "").trim().length === 0) {
      const kind = pill.dataset.tokenKind as ComposerTokenKind | undefined;
      const id = pill.dataset.tokenId;
      if (kind && id) removed.push({ kind, id });
      pill.remove();
    }
  }
  return removed;
}

function serializedTokenLength(kind: string, id: string): number {
  return `[[tomo-${kind}:${id}]]`.length;
}

function serializedNodeLength(node: Node): number {
  if (node.nodeType === Node.TEXT_NODE) {
    return (node.textContent ?? "").replace(/\u00a0/g, " ").length;
  }
  if (node.nodeType === Node.ELEMENT_NODE) {
    const el = node as HTMLElement;
    const kind = el.dataset.tokenKind;
    const id = el.dataset.tokenId;
    if (kind && id) return serializedTokenLength(kind, id);
    if (el.tagName === "BR") return 1;
    let sum = 0;
    el.childNodes.forEach((c) => {
      sum += serializedNodeLength(c);
    });
    return sum;
  }
  return 0;
}

function serializedOffsetBeforeNode(root: HTMLElement, target: Node): number {
  let offset = 0;
  let found = false;
  const walk = (node: Node) => {
    if (found) return;
    if (node === target) {
      found = true;
      return;
    }
    if (node.nodeType === Node.TEXT_NODE) {
      offset += (node.textContent ?? "").replace(/\u00a0/g, " ").length;
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as HTMLElement;
      const kind = el.dataset.tokenKind;
      const id = el.dataset.tokenId;
      if (kind && id) {
        if (el.contains(target)) {
          found = true;
          return;
        }
        offset += serializedTokenLength(kind, id);
        return;
      }
      if (el.tagName === "BR") {
        offset += 1;
        return;
      }
      if ((el.tagName === "DIV" || el.tagName === "P") && offset > 0 && el.previousSibling) {
        offset += 1;
      }
      for (const child of Array.from(el.childNodes)) {
        walk(child);
        if (found) return;
      }
    }
  };
  for (const child of Array.from(root.childNodes)) {
    walk(child);
    if (found) break;
  }
  return offset;
}

function getCaretSerializedOffset(root: HTMLElement): number | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0) return null;
  const range = sel.getRangeAt(0);
  if (!root.contains(range.startContainer)) return null;

  let offset = 0;
  let found = false;
  const walk = (node: Node) => {
    if (found) return;
    if (node === range.startContainer) {
      if (node.nodeType === Node.TEXT_NODE) {
        offset += Math.min(range.startOffset, (node.textContent ?? "").length);
      } else if (node.nodeType === Node.ELEMENT_NODE) {
        const el = node as HTMLElement;
        for (let i = 0; i < Math.min(range.startOffset, el.childNodes.length); i++) {
          offset += serializedNodeLength(el.childNodes[i]);
        }
      }
      found = true;
      return;
    }
    if (node.nodeType === Node.TEXT_NODE) {
      offset += (node.textContent ?? "").replace(/\u00a0/g, " ").length;
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as HTMLElement;
      const kind = el.dataset.tokenKind;
      const id = el.dataset.tokenId;
      if (kind && id) {
        if (el.contains(range.startContainer)) {
          found = true;
          return;
        }
        offset += serializedTokenLength(kind, id);
        return;
      }
      if (el.tagName === "BR") {
        offset += 1;
        return;
      }
      if ((el.tagName === "DIV" || el.tagName === "P") && offset > 0 && el.previousSibling) {
        offset += 1;
      }
      for (const child of Array.from(el.childNodes)) {
        walk(child);
        if (found) return;
      }
    }
  };
  for (const child of Array.from(root.childNodes)) {
    walk(child);
    if (found) break;
  }
  return found ? offset : null;
}

function setCaretAtSerializedOffset(root: HTMLElement, targetOffset: number) {
  const sel = window.getSelection();
  if (!sel) return;
  const clamped = Math.max(0, targetOffset);
  let consumed = 0;
  let placed = false;

  const placeIn = (node: Node, local: number) => {
    const r = document.createRange();
    if (node.nodeType === Node.TEXT_NODE) {
      const len = (node.textContent ?? "").length;
      r.setStart(node, Math.max(0, Math.min(local, len)));
    } else {
      r.setStartAfter(node);
    }
    r.collapse(true);
    sel.removeAllRanges();
    sel.addRange(r);
    placed = true;
  };

  const walk = (node: Node) => {
    if (placed) return;
    if (node.nodeType === Node.TEXT_NODE) {
      const len = (node.textContent ?? "").length;
      if (consumed + len >= clamped) {
        placeIn(node, clamped - consumed);
        return;
      }
      consumed += len;
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as HTMLElement;
      const kind = el.dataset.tokenKind;
      const id = el.dataset.tokenId;
      if (kind && id) {
        const len = serializedTokenLength(kind, id);
        if (consumed + len > clamped) {
          const r = document.createRange();
          if (clamped <= consumed) r.setStartBefore(el);
          else r.setStartAfter(el);
          r.collapse(true);
          sel.removeAllRanges();
          sel.addRange(r);
          placed = true;
          return;
        }
        consumed += len;
        if (consumed === clamped) {
          const next = el.nextSibling;
          if (next && next.nodeType === Node.TEXT_NODE) {
            placeIn(next, 0);
          } else {
            placeIn(el, 0);
          }
          return;
        }
        return;
      }
      if (el.tagName === "BR") {
        consumed += 1;
        if (consumed >= clamped) {
          const r = document.createRange();
          r.setStartAfter(el);
          r.collapse(true);
          sel.removeAllRanges();
          sel.addRange(r);
          placed = true;
        }
        return;
      }
      for (const child of Array.from(el.childNodes)) {
        walk(child);
        if (placed) return;
      }
    }
  };

  for (const child of Array.from(root.childNodes)) {
    walk(child);
    if (placed) return;
  }
  if (!placed) {
    placeCaretAtEnd(root);
  }
}

function serializeEditorNode(root: HTMLElement): string {
  const parts: string[] = [];
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      parts.push((node.textContent ?? "").replace(/\u00a0/g, " "));
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as HTMLElement;
      const tokenKind = el.dataset.tokenKind as ComposerTokenKind | undefined;
      const tokenId = el.dataset.tokenId;
      if (tokenKind && tokenId) {
        if ((el.textContent ?? "").trim().length > 0) {
          parts.push(`[[tomo-${tokenKind}:${tokenId}]]`);
        }
        return;
      }
      if (el.tagName === "BR") {
        parts.push("\n");
        return;
      }
      if (el.tagName === "DIV" || el.tagName === "P") {
        if (parts.length > 0 && !parts[parts.length - 1].endsWith("\n")) {
          parts.push("\n");
        }
        el.childNodes.forEach(walk);
        return;
      }
      el.childNodes.forEach(walk);
    }
  };
  root.childNodes.forEach(walk);
  return parts.join("");
}

function placeCaretAfterNode(node: Node) {
  const sel = window.getSelection();
  if (!sel) return;
  const range = document.createRange();
  // In macOS WKWebView, placing the caret INSIDE a text node avoids jumping to offset 0.
  if (node.nodeType === Node.TEXT_NODE) {
    const len = node.textContent?.length ?? 0;
    range.setStart(node, len);
  } else {
    range.setStartAfter(node);
  }
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
}

function placeCaretAtEnd(root: HTMLElement) {
  const sel = window.getSelection();
  if (!sel) return;
  const range = document.createRange();
  range.selectNodeContents(root);
  range.collapse(false);
  sel.removeAllRanges();
  sel.addRange(range);
}

function detectInlineMentionAtSelection(
  root: HTMLElement,
): { node: Text; startOffset: number; endOffset: number; query: string } | null {
  const sel = window.getSelection();
  if (!sel || !sel.isCollapsed || sel.rangeCount === 0) return null;
  const range = sel.getRangeAt(0);
  if (!root.contains(range.startContainer)) return null;
  if (range.startContainer.nodeType !== Node.TEXT_NODE) return null;

  const textNode = range.startContainer as Text;
  const offset = range.startOffset;
  const before = (textNode.textContent ?? "").slice(0, offset);
  const atIdx = before.lastIndexOf("@");
  if (atIdx === -1) return null;
  const prevChar = atIdx > 0 ? before[atIdx - 1] : null;
  if (prevChar !== null && !/[\s\u00a0]/.test(prevChar)) {
    return null;
  }
  const query = before.slice(atIdx + 1);
  if (/[\s\n\u00a0@]/.test(query)) return null;
  return { node: textNode, startOffset: atIdx, endOffset: offset, query };
}

function detectInlineSlashAtSelection(
  root: HTMLElement,
): { node: Text; startOffset: number; endOffset: number; query: string } | null {
  const sel = window.getSelection();
  if (!sel || !sel.isCollapsed || sel.rangeCount === 0) return null;
  const range = sel.getRangeAt(0);
  if (!root.contains(range.startContainer)) return null;
  if (range.startContainer.nodeType !== Node.TEXT_NODE) return null;

  const textNode = range.startContainer as Text;
  const offset = range.startOffset;
  const before = (textNode.textContent ?? "").slice(0, offset);
  const slashIdx = before.lastIndexOf("/");
  if (slashIdx === -1) return null;
  const prevChar = slashIdx > 0 ? before[slashIdx - 1] : null;
  if (prevChar !== null && !/[\s\u00a0]/.test(prevChar)) {
    return null;
  }
  const query = before.slice(slashIdx + 1);
  // Auto-close on path-like input such as `/Users/...`.
  if (/[\s\n\u00a0/]/.test(query)) return null;
  return { node: textNode, startOffset: slashIdx, endOffset: offset, query };
}

export interface PromptInputRichEditorProps {
  value: string;
  onChange: (next: string) => void;
  placeholder?: string;
  disabled?: boolean;
  className?: string;
  tokenVersion?: number;
  resolveToken: (kind: ComposerTokenKind, id: string) => ComposerTokenMeta;
  onClickToken?: (kind: ComposerTokenKind, id: string) => void;
  onTokensRemoved?: (removed: Array<{ kind: ComposerTokenKind; id: string }>) => void;
  onPasteFiles?: (files: File[]) => void;
  onMentionTriggerChange?: (trigger: { query: string } | null) => void;
  onSlashTriggerChange?: (trigger: { query: string } | null) => void;
  onKeyDown?: (e: KeyboardEvent<HTMLDivElement>) => void;
  onBlur?: () => void;
  onSubmitShortcut?: () => void;
  "data-testid"?: string;
}

export const PromptInputRichEditor = forwardRef<
  PromptInputRichEditorHandle,
  PromptInputRichEditorProps
>(function PromptInputRichEditor(
  {
    value,
    onChange,
    placeholder,
    disabled = false,
    className,
    tokenVersion = 0,
    resolveToken,
    onClickToken,
    onTokensRemoved,
    onPasteFiles,
    onMentionTriggerChange,
    onSlashTriggerChange,
    onKeyDown,
    onBlur,
    onSubmitShortcut,
    "data-testid": testId = "composer-rich-editor",
  },
  forwardedRef,
) {
  const editorRef = useRef<HTMLDivElement | null>(null);
  const followCaret = useCaretFollow(editorRef);
  const isComposingRef = useRef(false);
  const lastEmittedRef = useRef<string>(value);
  const lastTokenVersionRef = useRef<number>(tokenVersion);
  const savedRangeRef = useRef<Range | null>(null);
  const savedOffsetRef = useRef<number | null>(null);
  const resolveTokenRef = useRef(resolveToken);
  resolveTokenRef.current = resolveToken;
  const onClickTokenRef = useRef(onClickToken);
  onClickTokenRef.current = onClickToken;
  const onTokensRemovedRef = useRef(onTokensRemoved);
  onTokensRemovedRef.current = onTokensRemoved;
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  const emitChangeFromDom = useCallback(() => {
    const el = editorRef.current;
    if (!el) return;
    const hollowed = cleanupHollowTokens(el);
    if (hollowed.length > 0) {
      onTokensRemovedRef.current?.(hollowed);
    }
    const serialized = serializeEditorNode(el);
    lastEmittedRef.current = serialized;
    onChangeRef.current(serialized);
  }, []);

  const handleRemoveTokenEl = useCallback(
    (tokenEl: HTMLSpanElement) => {
      const el = editorRef.current;
      const parent = tokenEl.parentNode;
      if (!el || !parent) return;
      const restoreOffset = serializedOffsetBeforeNode(el, tokenEl);
      const removedKind = tokenEl.dataset.tokenKind as ComposerTokenKind | undefined;
      const removedId = tokenEl.dataset.tokenId;
      const next = tokenEl.nextSibling;
      const prev = tokenEl.previousSibling;
      parent.removeChild(tokenEl);
      if (
        next &&
        next.nodeType === Node.TEXT_NODE &&
        /^[\s\u00a0]/.test(next.textContent ?? "")
      ) {
        const text = next.textContent ?? "";
        if (
          !prev ||
          prev.nodeType !== Node.TEXT_NODE ||
          /[\s\u00a0]$/.test(prev.textContent ?? "")
        ) {
          next.textContent = text.slice(1);
        }
      }
      if (removedKind && removedId) {
        onTokensRemovedRef.current?.([{ kind: removedKind, id: removedId }]);
      }
      el.focus();
      setCaretAtSerializedOffset(el, restoreOffset);
      savedOffsetRef.current = restoreOffset;
      const sel = window.getSelection();
      if (sel && sel.rangeCount > 0 && el.contains(sel.getRangeAt(0).startContainer)) {
        savedRangeRef.current = sel.getRangeAt(0).cloneRange();
      }
      emitChangeFromDom();
    },
    [emitChangeFromDom],
  );

  const renderDomFromValue = useCallback(
    (el: HTMLElement, text: string) => {
      while (el.firstChild) el.removeChild(el.firstChild);
      if (!text) return;

      const frag = document.createDocumentFragment();
      TOKEN_RE.lastIndex = 0;
      let lastIdx = 0;
      let m: RegExpExecArray | null;
      while ((m = TOKEN_RE.exec(text)) !== null) {
        if (m.index > lastIdx) {
          const chunk = text.slice(lastIdx, m.index);
          const lines = chunk.split("\n");
          lines.forEach((line, i) => {
            if (i > 0) frag.appendChild(document.createElement("br"));
            if (line.length > 0) frag.appendChild(document.createTextNode(line));
          });
        }
        const kind = m[1] as ComposerTokenKind;
        const id = m[2];
        const meta = resolveTokenRef.current(kind, id);
        frag.appendChild(
          createTokenElement(
            kind,
            id,
            meta,
            (k, tid) => onClickTokenRef.current?.(k, tid),
          ),
        );
        lastIdx = m.index + m[0].length;
      }
      if (lastIdx < text.length) {
        const tail = text.slice(lastIdx);
        const lines = tail.split("\n");
        lines.forEach((line, i) => {
          if (i > 0) frag.appendChild(document.createElement("br"));
          if (line.length > 0) frag.appendChild(document.createTextNode(line));
        });
      }
      el.appendChild(frag);
    },
    [handleRemoveTokenEl],
  );

  const saveSelection = useCallback(() => {
    const el = editorRef.current;
    const sel = window.getSelection();
    if (!el || !sel || sel.rangeCount === 0) return;
    const r = sel.getRangeAt(0);
    if (el.contains(r.startContainer)) {
      savedRangeRef.current = r.cloneRange();
      const off = getCaretSerializedOffset(el);
      if (off !== null) savedOffsetRef.current = off;
    }
  }, []);

  const syncTrigger = useCallback(() => {
    const el = editorRef.current;
    if (!el || isComposingRef.current) return;
    const mentionTrig = detectInlineMentionAtSelection(el);
    if (mentionTrig) {
      onMentionTriggerChange?.({ query: mentionTrig.query });
      onSlashTriggerChange?.(null);
      return;
    }
    onMentionTriggerChange?.(null);
    const slashTrig = detectInlineSlashAtSelection(el);
    onSlashTriggerChange?.(slashTrig ? { query: slashTrig.query } : null);
  }, [onMentionTriggerChange, onSlashTriggerChange]);

  useEffect(() => {
    const el = editorRef.current;
    if (!el || isComposingRef.current) return;
    const currentDom = serializeEditorNode(el);
    const versionChanged = lastTokenVersionRef.current !== tokenVersion;
    if (value !== currentDom || versionChanged) {
      const hadFocus = document.activeElement === el;
      const liveOffset = hadFocus ? getCaretSerializedOffset(el) : null;
      const restoreOffset = liveOffset ?? savedOffsetRef.current;
      const scrollTop = el.scrollTop;
      renderDomFromValue(el, value);
      el.scrollTop = scrollTop;
      lastEmittedRef.current = value;
      lastTokenVersionRef.current = tokenVersion;
      if (hadFocus) {
        if (restoreOffset !== null) {
          setCaretAtSerializedOffset(el, Math.min(restoreOffset, value.length));
          savedOffsetRef.current = Math.min(restoreOffset, value.length);
        } else {
          placeCaretAtEnd(el);
          savedOffsetRef.current = value.length;
        }
        const sel = window.getSelection();
        if (sel && sel.rangeCount > 0 && el.contains(sel.getRangeAt(0).startContainer)) {
          savedRangeRef.current = sel.getRangeAt(0).cloneRange();
        }
        followCaret();
      } else if (restoreOffset !== null) {
        savedOffsetRef.current = Math.min(restoreOffset, value.length);
      }
    }
  }, [value, tokenVersion, renderDomFromValue, followCaret]);

  const insertTokenString = useCallback(
    (tokenStr: string, targetRange?: Range | null) => {
      const el = editorRef.current;
      if (!el) return;
      const m = SINGLE_TOKEN_RE.exec(tokenStr);
      if (!m) return;
      const kind = m[1] as ComposerTokenKind;
      const id = m[2];
      const meta = resolveTokenRef.current(kind, id);
      const tokenEl = createTokenElement(
        kind,
        id,
        meta,
        (k, tid) => onClickTokenRef.current?.(k, tid),
      );
      const spacer = document.createTextNode("\u00a0");

      el.focus();
      const sel = window.getSelection();
      let range: Range | null = targetRange ? targetRange.cloneRange() : null;
      if (!range && sel && sel.rangeCount > 0) {
        const cur = sel.getRangeAt(0);
        if (el.contains(cur.startContainer)) {
          range = cur.cloneRange();
        }
      }
      if (!range && savedRangeRef.current && el.contains(savedRangeRef.current.startContainer)) {
        range = savedRangeRef.current.cloneRange();
      }
      if (!range) {
        placeCaretAtEnd(el);
        const curSel = window.getSelection();
        if (curSel && curSel.rangeCount > 0) {
          range = curSel.getRangeAt(0).cloneRange();
        }
      }

      if (range) {
        range.deleteContents();
        range.insertNode(spacer);
        range.insertNode(tokenEl);
        placeCaretAfterNode(spacer);
        savedRangeRef.current = window.getSelection()?.getRangeAt(0).cloneRange() ?? null;
        savedOffsetRef.current = getCaretSerializedOffset(el);
      } else {
        el.appendChild(tokenEl);
        el.appendChild(spacer);
        placeCaretAfterNode(spacer);
        savedOffsetRef.current = getCaretSerializedOffset(el);
      }
      followCaret(true);
      emitChangeFromDom();
    },
    [emitChangeFromDom, followCaret],
  );

  const removeTokenById = useCallback(
    (kind: ComposerTokenKind, id: string): boolean => {
      const el = editorRef.current;
      if (!el) return false;
      const matches = Array.from(
        el.querySelectorAll<HTMLSpanElement>("[data-token-kind][data-token-id]"),
      ).filter((span) => span.dataset.tokenKind === kind && span.dataset.tokenId === id);
      if (matches.length === 0) return false;

      const hadFocus = document.activeElement === el;
      let caretOffset =
        (hadFocus ? getCaretSerializedOffset(el) : null) ??
        savedOffsetRef.current ??
        serializeEditorNode(el).length;

      // Remove from end to start so earlier offsets remain valid while adjusting caretOffset.
      for (let i = matches.length - 1; i >= 0; i--) {
        const tokenEl = matches[i];
        const parent = tokenEl.parentNode;
        if (!parent) continue;
        const startOff = serializedOffsetBeforeNode(el, tokenEl);
        const tokenLen = serializedTokenLength(kind, id);
        let removedLen = tokenLen;

        const next = tokenEl.nextSibling;
        const prev = tokenEl.previousSibling;
        parent.removeChild(tokenEl);

        if (
          next &&
          next.nodeType === Node.TEXT_NODE &&
          /^[\s\u00a0]/.test(next.textContent ?? "")
        ) {
          const text = next.textContent ?? "";
          if (
            !prev ||
            prev.nodeType !== Node.TEXT_NODE ||
            /[\s\u00a0]$/.test(prev.textContent ?? "")
          ) {
            next.textContent = text.slice(1);
            removedLen += 1;
          }
        }

        if (caretOffset >= startOff + removedLen) {
          caretOffset -= removedLen;
        } else if (caretOffset > startOff) {
          caretOffset = startOff;
        }
      }

      const finalLen = serializeEditorNode(el).length;
      const clampedOffset = Math.max(0, Math.min(caretOffset, finalLen));
      savedOffsetRef.current = clampedOffset;
      if (hadFocus || el.matches(":focus-within")) {
        el.focus();
        setCaretAtSerializedOffset(el, clampedOffset);
        const sel = window.getSelection();
        if (sel && sel.rangeCount > 0 && el.contains(sel.getRangeAt(0).startContainer)) {
          savedRangeRef.current = sel.getRangeAt(0).cloneRange();
        }
      } else {
        savedRangeRef.current = null;
      }
      emitChangeFromDom();
      return true;
    },
    [emitChangeFromDom],
  );

  useImperativeHandle(
    forwardedRef,
    () => ({
      focus: () => {
        editorRef.current?.focus();
      },
      insertTokenAtCaret: (tokenStr: string) => {
        insertTokenString(tokenStr, savedRangeRef.current);
      },
      removeToken: removeTokenById,
      replaceMentionTriggerWithToken: (tokenStr: string) => {
        const el = editorRef.current;
        if (!el) return;
        const trig = detectInlineMentionAtSelection(el);
        if (trig) {
          const r = document.createRange();
          r.setStart(trig.node, trig.startOffset);
          r.setEnd(trig.node, trig.endOffset);
          insertTokenString(tokenStr, r);
          onMentionTriggerChange?.(null);
          return;
        }
        insertTokenString(tokenStr, savedRangeRef.current);
        onMentionTriggerChange?.(null);
      },
      replaceSlashTriggerWithToken: (tokenStr: string) => {
        const el = editorRef.current;
        if (!el) return;
        const trig = detectInlineSlashAtSelection(el);
        if (trig) {
          const r = document.createRange();
          r.setStart(trig.node, trig.startOffset);
          r.setEnd(trig.node, trig.endOffset);
          insertTokenString(tokenStr, r);
          onSlashTriggerChange?.(null);
          return;
        }
        insertTokenString(tokenStr, savedRangeRef.current);
        onSlashTriggerChange?.(null);
      },
    }),
    [insertTokenString, removeTokenById, onMentionTriggerChange, onSlashTriggerChange],
  );

  const tryRemoveAdjacentToken = (dir: "back" | "forward"): boolean => {
    const el = editorRef.current;
    const sel = window.getSelection();
    if (!el || !sel || !sel.isCollapsed || sel.rangeCount === 0) return false;
    const range = sel.getRangeAt(0);
    if (!el.contains(range.startContainer)) return false;

    let candidate: Node | null = null;
    if (range.startContainer.nodeType === Node.TEXT_NODE) {
      const textNode = range.startContainer as Text;
      const text = textNode.textContent ?? "";
      const len = text.length;
      if (dir === "back" && range.startOffset === 0) {
        candidate = textNode.previousSibling;
      } else if (
        dir === "back" &&
        range.startOffset > 0 &&
        /^[\s\u00a0]+$/.test(text.slice(0, range.startOffset)) &&
        textNode.previousSibling?.nodeType === Node.ELEMENT_NODE &&
        (textNode.previousSibling as HTMLElement).dataset.tokenKind
      ) {
        candidate = textNode.previousSibling;
      } else if (dir === "forward" && range.startOffset === len) {
        candidate = textNode.nextSibling;
      }
    } else if (range.startContainer === el) {
      const idx = range.startOffset;
      candidate =
        dir === "back" ? (idx > 0 ? el.childNodes[idx - 1] : null) : el.childNodes[idx] ?? null;
    }

    if (
      candidate &&
      candidate.nodeType === Node.ELEMENT_NODE &&
      (candidate as HTMLElement).dataset.tokenKind
    ) {
      handleRemoveTokenEl(candidate as HTMLSpanElement);
      return true;
    }
    return false;
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(e);
    if (e.defaultPrevented || isComposingRef.current || isImeKey(e)) {
      return;
    }
    if (e.key === "Backspace" && tryRemoveAdjacentToken("back")) {
      e.preventDefault();
      onMentionTriggerChange?.(null);
      return;
    }
    if (e.key === "Delete" && tryRemoveAdjacentToken("forward")) {
      e.preventDefault();
      onMentionTriggerChange?.(null);
      return;
    }
    if (e.key === "Enter" && (!e.shiftKey || e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      onSubmitShortcut?.();
    }
  };

  const handlePaste = (e: ClipboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    const items = Array.from(e.clipboardData?.items ?? []);
    const files: File[] = [];
    for (const item of items) {
      if (item.kind === "file") {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length === 0 && e.clipboardData?.files?.length) {
      files.push(...Array.from(e.clipboardData.files));
    }
    // Office programs add a picture of the copied cells or words to the text.
    const copiedText = files.every((f) => f.type.startsWith("image/")) && !!e.clipboardData?.getData("text/plain").trim();
    if (files.length > 0 && onPasteFiles && !copiedText) {
      e.preventDefault();
      saveSelection();
      onPasteFiles(files);
      return;
    }

    const plain = e.clipboardData?.getData("text/plain") ?? "";
    if (!plain) return;
    e.preventDefault();
    const el = editorRef.current;
    const sel = window.getSelection();
    if (!el || !sel || sel.rangeCount === 0) return;
    const range = sel.getRangeAt(0);
    if (!el.contains(range.startContainer)) return;
    range.deleteContents();
    const frag = document.createDocumentFragment();
    const lines = plain.replace(/\r\n/g, "\n").split("\n");
    let lastNode: Node | null = null;
    lines.forEach((line, idx) => {
      if (idx > 0) {
        lastNode = document.createElement("br");
        frag.appendChild(lastNode);
      }
      if (line.length > 0) {
        lastNode = document.createTextNode(line);
        frag.appendChild(lastNode);
      }
    });
    range.insertNode(frag);
    if (lastNode) placeCaretAfterNode(lastNode);
    followCaret(true);
    saveSelection();
    emitChangeFromDom();
    syncTrigger();
  };

  return (
    <div className="relative w-full">
      {value.length === 0 && placeholder && (
        <span
          aria-hidden="true"
          className="pointer-events-none absolute left-0 top-0.5 select-none text-sm leading-relaxed text-fg-subtle"
        >
          {placeholder}
        </span>
      )}
      <div
        ref={editorRef}
        data-testid={testId}
        contentEditable={!disabled}
        suppressContentEditableWarning
        role="textbox"
        aria-multiline="true"
        aria-disabled={disabled}
        aria-placeholder={placeholder}
        onInput={() => {
          // Dictation can stay in composition for a whole paragraph, so follow it there too.
          followCaret();
          if (isComposingRef.current) return;
          saveSelection();
          emitChangeFromDom();
          syncTrigger();
        }}
        onCompositionStart={() => {
          isComposingRef.current = true;
        }}
        onCompositionEnd={() => {
          isComposingRef.current = false;
          saveSelection();
          emitChangeFromDom();
          syncTrigger();
        }}
        onClick={() => {
          saveSelection();
          syncTrigger();
        }}
        onKeyUp={(e) => {
          if (
            e.key === "ArrowDown" ||
            e.key === "ArrowUp" ||
            e.key === "Enter" ||
            e.key === "Tab" ||
            e.key === "Escape"
          ) {
            return;
          }
          saveSelection();
          syncTrigger();
        }}
        onKeyDown={handleKeyDown}
        onPaste={handlePaste}
        onBlur={() => {
          saveSelection();
          onMentionTriggerChange?.(null);
          onSlashTriggerChange?.(null);
          onBlur?.();
        }}
        className={cn(
          "max-h-[168px] min-h-[50px] w-full overflow-x-hidden overflow-y-auto whitespace-pre-wrap break-words bg-transparent px-0 py-0.5 text-sm leading-relaxed text-fg outline-none thin-scroll",
          disabled && "cursor-not-allowed opacity-50",
          className,
        )}
      />
    </div>
  );
});

export function PromptInput({
  onSubmit,
  className,
  children,
}: {
  onSubmit: () => void;
  className?: string;
  children: ReactNode;
}) {
  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit();
  };

  return (
    <form
      onSubmit={handleSubmit}
      className={cn(
        "flex flex-col rounded-3xl border border-border bg-card shadow-sm px-4 pt-3 pb-2.5 transition-colors focus-within:border-border-strong",
        className,
      )}
    >
      {children}
    </form>
  );
}

export const PromptInputTextarea = forwardRef<
  HTMLTextAreaElement,
  TextareaHTMLAttributes<HTMLTextAreaElement> & {
    onSubmitShortcut?: () => void;
  }
>(function PromptInputTextarea(
  { className, onSubmitShortcut, value, onKeyDown, ...props },
  forwardedRef,
) {
  const innerRef = useRef<HTMLTextAreaElement | null>(null);
  const followCaret = useCaretFollow(innerRef);

  useLayoutEffect(() => {
    const el = innerRef.current;
    if (!el) return;
    // Measuring with `height: auto` resets the scroll position.
    const scrollTop = el.scrollTop;
    el.style.height = "auto";
    const nextHeight = Math.min(168, Math.max(50, el.scrollHeight));
    el.style.height = `${nextHeight}px`;
    el.style.overflowY = el.scrollHeight > 168 ? "auto" : "hidden";
    el.scrollTop = scrollTop;
    followCaret();
  }, [value, followCaret]);

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    onKeyDown?.(e);
    if (e.defaultPrevented || isImeKey(e)) return;
    if (e.key === "Enter" && (!e.shiftKey || e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      onSubmitShortcut?.();
    }
  };

  return (
    <textarea
      ref={(node) => {
        innerRef.current = node;
        if (typeof forwardedRef === "function") {
          forwardedRef(node);
        } else if (forwardedRef) {
          forwardedRef.current = node;
        }
      }}
      value={value}
      rows={1}
      onKeyDown={handleKeyDown}
      className={cn(
        "max-h-[168px] min-h-[50px] w-full resize-none overflow-x-hidden overflow-y-hidden bg-transparent px-0 py-0.5 text-sm leading-relaxed text-fg placeholder:text-fg-subtle outline-none disabled:cursor-not-allowed disabled:opacity-50 thin-scroll",
        className,
      )}
      {...props}
    />
  );
});

export function PromptInputToolbar({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("mt-2 flex items-end justify-between gap-2", className)}>
      {children}
    </div>
  );
}

export function PromptInputTools({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn("flex min-w-0 flex-wrap items-center gap-1.5", className)}
    >
      {children}
    </div>
  );
}

export function PromptInputSubmit({
  status = "ready",
  disabled = false,
  locked = false,
  onStop,
  ariaLabel,
  className,
}: {
  status?: PromptSubmitStatus;
  disabled?: boolean;
  locked?: boolean;
  onStop?: () => void;
  ariaLabel: string;
  className?: string;
}) {
  const isStreaming = status === "streaming";
  const isSubmitted = status === "submitted";
  const isError = status === "error";

  if ((isStreaming || isSubmitted) && onStop) {
    return (
      <Button
        type="button"
        variant="danger"
        size="icon"
        onClick={onStop}
        aria-label={ariaLabel}
        className={cn("h-8 w-8 rounded-full", className)}
      >
        <Stop className="h-3.5 w-3.5" weight="fill" />
      </Button>
    );
  }

  return (
    <Button
      type="submit"
      variant={isError ? "danger" : "default"}
      size="icon"
      disabled={disabled || isSubmitted}
      aria-label={ariaLabel}
      className={cn("h-8 w-8 rounded-full", className)}
    >
      {isSubmitted ? (
        <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
      ) : locked ? (
        <Lock className="h-3.5 w-3.5" />
      ) : isError ? (
        <WarningCircle className="h-3.5 w-3.5" />
      ) : (
        <ArrowUp className="h-3.5 w-3.5" weight="bold" />
      )}
    </Button>
  );
}
