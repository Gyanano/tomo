import { isImeKey } from "@/lib/utils";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowLeft, PencilSimple, SpinnerGap, X } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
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
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Textarea } from "@/components/ui/textarea";
import { SafeMarkdown } from "@/components/ai/message";

/** Fills the whole sidebar with one thing, so that nothing else is in the way. */
export function FocusPage({
  title,
  unsaved = false,
  actions,
  onBack,
  onClose,
  children,
}: {
  title: string;
  /** Asks before the page is left. */
  unsaved?: boolean;
  actions?: ReactNode;
  onBack: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const { t } = useI18n();
  const [leaving, setLeaving] = useState<(() => void) | null>(null);
  const leave = (go: () => void) => (unsaved ? setLeaving(() => go) : go());
  return (
    <section
      data-testid="focus-page"
      aria-label={title}
      className="tomo-push-in flex min-h-0 flex-1 flex-col"
      onKeyDown={(e) => {
        if (e.key === "Escape" && !isImeKey(e) && !leaving) {
          e.stopPropagation();
          leave(onBack);
        }
      }}
    >
      <header className="flex h-11 shrink-0 items-center gap-1 border-b border-border/60 px-2">
        <Button
          variant="ghost"
          size="icon-sm"
          className="h-7 w-7 shrink-0"
          aria-label={t("focus.back")}
          onClick={() => leave(onBack)}
        >
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <h2 className="min-w-0 flex-1 truncate text-xs font-semibold text-fg">{title}</h2>
        {actions}
        <Button
          variant="ghost"
          size="icon-sm"
          className="h-7 w-7 shrink-0"
          aria-label={t("common.close")}
          onClick={() => leave(onClose)}
        >
          <X className="h-3.5 w-3.5" />
        </Button>
      </header>
      {children}
      <AlertDialog open={leaving !== null} onOpenChange={(open) => !open && setLeaving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("focus.unsavedTitle")}</AlertDialogTitle>
            <AlertDialogDescription>{t("focus.unsavedText")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("focus.keepEditing")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => leaving?.()}>{t("focus.discard")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

/** Edits that were not saved when the sidebar went away, by document. */
const drafts = new Map<string, string>();

/** A text to read. Only after "Edit" it becomes a field, which then fills the page. */
export function DocumentPage({
  id,
  title,
  text,
  loadError = null,
  emptyText,
  placeholder,
  editable,
  plain = false,
  extra,
  onSave,
  onBack,
  onClose,
}: {
  id: string;
  title: string;
  /** `null` while it loads. */
  text: string | null;
  loadError?: string | null;
  emptyText: string;
  placeholder?: string;
  editable: boolean;
  /** Shows the text as it is instead of as Markdown. */
  plain?: boolean;
  extra?: ReactNode;
  /** Resolves to `false` when it was not saved. */
  onSave: (text: string) => Promise<boolean>;
  onBack: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState<string | null>(() => drafts.get(id) ?? null);
  const [saving, setSaving] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const editing = draft !== null && text !== null;
  const changed = editing && draft !== text;

  const latest = useRef<string | null>(null);
  latest.current = changed ? draft : null;
  useEffect(
    () => () => {
      if (latest.current === null) drafts.delete(id);
      else drafts.set(id, latest.current);
    },
    [id],
  );
  useEffect(() => {
    if (editing) field.current?.focus();
  }, [editing]);

  const discard = (go: () => void) => () => {
    latest.current = null;
    go();
  };
  const save = async () => {
    if (!changed || draft === null) return;
    setSaving(true);
    const saved = await onSave(draft);
    setSaving(false);
    if (saved) setDraft(null);
  };

  return (
    <FocusPage
      title={title}
      unsaved={changed}
      onBack={discard(onBack)}
      onClose={discard(onClose)}
      actions={
        editing ? (
          <>
            <Button
              variant="ghost"
              size="sm"
              className="h-7 text-[11px]"
              disabled={saving}
              onClick={() => setDraft(null)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              size="sm"
              className="h-7 text-[11px]"
              disabled={!changed || saving}
              onClick={() => void save()}
            >
              {saving && <SpinnerGap className="h-3 w-3 animate-spin" />}
              {t("common.save")}
            </Button>
          </>
        ) : (
          <>
            {extra}
            {editable && text !== null && (
              <Button
                variant="outline"
                size="sm"
                className="h-7 gap-1 text-[11px]"
                onClick={() => setDraft(text)}
              >
                <PencilSimple className="h-3 w-3" />
                {t("focus.edit")}
              </Button>
            )}
          </>
        )
      }
    >
      {loadError ? (
        <p className="m-3 rounded-md border border-status-danger/30 bg-status-danger-soft px-2 py-1.5 text-[11px] text-status-danger">
          {loadError}
        </p>
      ) : text === null ? (
        <div className="flex flex-1 items-center justify-center">
          <SpinnerGap className="h-4 w-4 animate-spin text-fg-subtle" />
        </div>
      ) : editing ? (
        <Textarea
          ref={field}
          value={draft}
          disabled={saving}
          aria-label={title}
          placeholder={placeholder}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "s") {
              e.preventDefault();
              void save();
            }
          }}
          className="thin-scroll min-h-0 flex-1 resize-none rounded-none border-0 bg-bg-base px-4 py-3 text-xs leading-relaxed focus-visible:ring-0"
        />
      ) : text.trim() === "" ? (
        <p className="flex flex-1 items-center justify-center px-8 text-center text-xs leading-relaxed text-fg-subtle">
          {emptyText}
        </p>
      ) : (
        <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
          <div className="select-text px-4 py-3 text-xs leading-relaxed text-fg">
            {plain ? (
              <p className="whitespace-pre-wrap break-words font-mono text-[11px]">{text}</p>
            ) : (
              <SafeMarkdown text={text} />
            )}
          </div>
        </ScrollArea>
      )}
    </FocusPage>
  );
}
