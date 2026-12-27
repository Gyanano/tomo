import { useEffect } from "react";
import { ArrowUpRight, CalendarDots } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { usePreferences } from "@/lib/preferences";
import { Button } from "./ui/button";
import { Separator } from "./ui/separator";
import { Switch } from "./ui/switch";
import { Badge } from "./ui/badge";
import { Card } from "./ui/card";
import { toast } from "./ui/sonner";

const presets = [
  {
    id: "daily",
    hour: 9,
    day: null,
    title: "schedule.daily",
    prompt: "schedule.dailyBrief",
    time: "schedule.morning",
  },
  {
    id: "weekly",
    hour: 16,
    day: 5,
    title: "schedule.weekly",
    prompt: "schedule.weeklyBrief",
    time: "schedule.friday",
  },
] as const;

export function useSchedule() {
  const { t } = useI18n();
  const [enabled, setEnabled] = usePreferences("tomo.schedule", {
    daily: false,
    weekly: false,
  });
  useEffect(() => {
    const check = () => {
      const now = new Date();
      for (const preset of presets) {
        if (
          !enabled[preset.id] ||
          now.getHours() !== preset.hour ||
          now.getMinutes() !== 0 ||
          (preset.day !== null && now.getDay() !== preset.day)
        )
          continue;
        const key = "tomo.lastReminder." + preset.id;
        try {
          if (localStorage.getItem(key) === now.toDateString()) continue;
          localStorage.setItem(key, now.toDateString());
        } catch {
          /* Storage unavailable. */
        }
        toast(t("rail.schedule"), {
          description: t(preset.title),
          id: key,
          duration: 60000,
        });
      }
    };
    check();
    const timer = window.setInterval(check, 60000);
    return () => window.clearInterval(timer);
  }, [enabled, t]);
  return { enabled, setEnabled };
}

export function ScheduleView({
  enabled,
  setEnabled,
  onDraft,
}: ReturnType<typeof useSchedule> & { onDraft: (brief: string) => void }) {
  const { t } = useI18n();
  return (
    <div className="mx-auto w-full max-w-3xl overflow-y-auto p-5 sm:p-8">
      <h1 className="flex items-center gap-2 text-lg font-semibold">
        <CalendarDots size={22} />
        {t("rail.schedule")}
      </h1>
      <p className="mb-7 mt-2 text-sm leading-relaxed text-muted-foreground">
        {t("schedule.note")}
      </p>
      {presets.map((preset) => (
        <Card className="mb-4 rounded-2xl p-5" key={preset.id}>
          <div className="flex items-center justify-between gap-3">
            <h2 className="text-sm font-semibold">{t(preset.title)}</h2>
            <Switch
              aria-label={t(preset.title)}
              checked={enabled[preset.id]}
              onCheckedChange={(value) =>
                setEnabled({ ...enabled, [preset.id]: value })
              }
            />
          </div>
          <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
            {t(preset.prompt)}
          </p>
          <Separator className="my-4" />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <Badge className="rounded-full px-2 py-1">{t(preset.time)}</Badge>
            <Button
              variant="outline"
              className="rounded-full"
              onClick={() => onDraft(t(preset.prompt))}
            >
              {t("schedule.draft")}
              <ArrowUpRight size={14} />
            </Button>
          </div>
        </Card>
      ))}
    </div>
  );
}
