import { useCallback, useEffect, useRef, type RefObject } from "react";

interface CaretBox {
  top: number;
  bottom: number;
}

const MIRRORED_STYLES = [
  "fontFamily",
  "fontSize",
  "fontStyle",
  "fontWeight",
  "letterSpacing",
  "lineHeight",
  "paddingBottom",
  "paddingLeft",
  "paddingRight",
  "paddingTop",
  "tabSize",
  "textIndent",
  "wordSpacing",
] as const;

/** A textarea does not expose the caret position, so lay the same text out in a hidden block. */
function textareaCaretBox(el: HTMLTextAreaElement): CaretBox {
  const caret = el.selectionEnd;
  if (caret === el.value.length) {
    return { top: el.scrollHeight - lineHeightOf(el), bottom: el.scrollHeight };
  }
  const computed = getComputedStyle(el);
  const mirror = document.createElement("div");
  for (const key of MIRRORED_STYLES) mirror.style[key] = computed[key];
  mirror.style.position = "absolute";
  mirror.style.visibility = "hidden";
  mirror.style.top = "0";
  mirror.style.left = "0";
  mirror.style.boxSizing = "border-box";
  mirror.style.width = `${el.clientWidth}px`;
  mirror.style.whiteSpace = "pre-wrap";
  mirror.style.overflowWrap = "break-word";
  const marker = document.createElement("span");
  // The text after the caret decides where the current word wraps.
  marker.textContent = el.value.slice(caret).split("\n", 1)[0] || "\u200b";
  mirror.append(el.value.slice(0, caret), marker);
  document.body.appendChild(mirror);
  const rect = marker.getClientRects()[0] ?? marker.getBoundingClientRect();
  const top = rect.top - mirror.getBoundingClientRect().top;
  mirror.remove();
  return { top, bottom: top + rect.height };
}

function editableCaretBox(el: HTMLElement): CaretBox | null {
  const sel = window.getSelection();
  if (!sel || !sel.focusNode || !el.contains(sel.focusNode)) return null;
  const range = document.createRange();
  range.setStart(sel.focusNode, sel.focusOffset);
  range.collapse(true);
  let rect: DOMRect | undefined = range.getClientRects()[0];
  if (!rect) {
    // A caret next to a <br> has no box of its own. Use the neighbouring node.
    const next = sel.focusNode.childNodes[sel.focusOffset];
    const neighbour = next ?? sel.focusNode.childNodes[sel.focusOffset - 1];
    if (!neighbour) return null;
    range.selectNode(neighbour);
    const rects = range.getClientRects();
    rect = next ? rects[0] : rects[rects.length - 1];
  }
  if (!rect) return null;
  const origin = el.getBoundingClientRect().top + el.clientTop - el.scrollTop;
  return { top: rect.top - origin, bottom: rect.bottom - origin };
}

function caretBoxOf(el: HTMLElement): CaretBox | null {
  const box =
    el instanceof HTMLTextAreaElement ? textareaCaretBox(el) : editableCaretBox(el);
  if (!box) return null;
  // Text boxes are shorter than their line. Grow the box so that the whole line is in view.
  const leading = Math.max(0, lineHeightOf(el) - (box.bottom - box.top)) / 2;
  return { top: box.top - leading, bottom: box.bottom + leading };
}

function lineHeightOf(el: HTMLElement): number {
  return parseFloat(getComputedStyle(el).lineHeight) || 20;
}

/**
 * Keeps the caret of a scrollable text field in view while text arrives.
 *
 * Browsers do this for typed keys only: WebKit skips it for dictated text, and no browser does it
 * for text that a script inserts. Following pauses when the user scrolls up, and resumes once
 * they scroll back down to the caret, use it, or paste.
 */
export function useCaretFollow(ref: RefObject<HTMLElement | null>) {
  const followRef = useRef(true);
  // Position that this hook has already seen, to tell the user's scrolling from its own.
  const lastTopRef = useRef(0);

  const pauseIfMovedUp = useCallback((el: HTMLElement): boolean => {
    // Shorter content and elastic overscroll also move up, but end at the bottom.
    const atBottom = el.scrollHeight - el.clientHeight - el.scrollTop <= 1;
    const movedUp = el.scrollTop < lastTopRef.current && !atBottom;
    lastTopRef.current = el.scrollTop;
    if (movedUp) followRef.current = false;
    return movedUp;
  }, []);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const resumeIfVisible = () => {
      const box = caretBoxOf(el);
      if (!box) return;
      if (box.bottom > el.scrollTop && box.top < el.scrollTop + el.clientHeight) {
        followRef.current = true;
      }
    };
    const onScroll = () => {
      const movedDown = el.scrollTop > lastTopRef.current;
      // An unmoved position belongs to a scroll that was already handled.
      if (!pauseIfMovedUp(el) && movedDown) resumeIfVisible();
    };
    const resume = () => {
      followRef.current = true;
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    el.addEventListener("click", resumeIfVisible);
    el.addEventListener("keyup", resumeIfVisible);
    el.addEventListener("paste", resume);
    return () => {
      el.removeEventListener("scroll", onScroll);
      el.removeEventListener("click", resumeIfVisible);
      el.removeEventListener("keyup", resumeIfVisible);
      el.removeEventListener("paste", resume);
    };
  }, [ref, pauseIfMovedUp]);

  /** Call after the content changed. `force` is for actions that the user aimed at the caret. */
  return useCallback(
    (force = false) => {
      const el = ref.current;
      if (!el) return;
      // Text can arrive before the event of the user's scrolling does.
      pauseIfMovedUp(el);
      const maxTop = el.scrollHeight - el.clientHeight;
      if (force || maxTop <= 0) followRef.current = true;
      const box = followRef.current && maxTop > 0 ? caretBoxOf(el) : null;
      if (box) {
        let top = el.scrollTop;
        if (box.bottom > top + el.clientHeight) top = box.bottom - el.clientHeight;
        else if (box.top < top) top = box.top;
        // On the last line, include the padding below it.
        if (el.scrollHeight - box.bottom < lineHeightOf(el)) top = maxTop;
        if (top !== el.scrollTop) el.scrollTop = top;
      }
      lastTopRef.current = el.scrollTop;
    },
    [ref, pauseIfMovedUp],
  );
}
