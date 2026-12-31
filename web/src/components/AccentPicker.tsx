import { ACCENTS, setAccent, useAccent, type AccentId } from "@/lib/accent";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

/** Chooses the color of buttons and switches. It shows at once. */
export function AccentPicker() {
  const { t } = useI18n();
  const accent = useAccent();
  return (
    <ToggleGroup
      type="single"
      value={accent}
      onValueChange={(id) => id && setAccent(id as AccentId)}
      aria-label={t("accent.label")}
      className="gap-1.5 border-0 bg-transparent p-0"
    >
      {ACCENTS.map(({ id, labelKey }) => (
        <Tip key={id} label={t(labelKey)}>
          <ToggleGroupItem
            value={id}
            data-testid={`accent-${id}`}
            aria-label={t(labelKey)}
            // The tooltip takes over `data-state`, so the choice is marked here.
            className={cn(
              "h-7 w-7 rounded-full border-2 bg-transparent p-[3px] hover:bg-transparent",
              accent === id ? "border-fg" : "border-transparent",
            )}
          >
            <span data-accent={id} className="accent-swatch h-full w-full rounded-full" />
          </ToggleGroupItem>
        </Tip>
      ))}
    </ToggleGroup>
  );
}
