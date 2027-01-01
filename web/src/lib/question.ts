import type { TranslateFn, TranslationKey } from "./i18n";

/** Start of each kernel notice (`default_question` in `turn_ops.rs`) and its text for the user. */
const SYSTEM_NOTICES: [string, TranslationKey][] = [
  ["The turn ended without declaring an outcome", "question.downgradeUndeclared"],
  ["The declared turn outcome was invalid", "question.downgradeMalformed"],
  ["Changes touched a protected path", "question.downgradeProtected"],
  ["This attempt read untrusted external content", "question.downgradeTainted"],
  ["Budget is exhausted", "question.downgradeBudget"],
  ["An external effect has an unknown outcome", "question.downgradeEffect"],
  ["Multiple candidate attempts exist", "question.downgradeCandidates"],
  ["The declared turn outcome did not satisfy", "question.downgradeGuard"],
];

/** The words of a question. Tomo itself asks some of them; the kernel text is English and must not
 * look like the words of a Bot. */
export function questionText(t: TranslateFn, question: string): { text: string; system: boolean } {
  const raw = question.trim();
  const notice = SYSTEM_NOTICES.find(([start]) => raw.startsWith(start));
  if (notice) return { text: t(notice[1]), system: true };
  const exhausted = raw.match(/^\[TOMO_PREFLIGHT_EXHAUSTED:(verify|review):(\d+)\](?:\r?\n([\s\S]*))?$/);
  if (!exhausted) return { text: raw, system: false };
  const [, source, rounds, tail] = exhausted;
  const head =
    source === "review"
      ? t("handoff.reviewExhaustedQuestion", { rounds })
      : rounds === "0"
        ? t("handoff.verifyFailedAsk")
        : t("handoff.verifyExhaustedQuestion", { rounds });
  return { text: tail?.trim() ? `${head}\n\n${tail.trim()}` : head, system: false };
}
