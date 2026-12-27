import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import type { LanguageSetting, LocaleCode } from "./types";
import { en, type Messages, type TranslationKey } from "./locales/en";
import { zhCN } from "./locales/zh-CN";
import { zhTW } from "./locales/zh-TW";
import { ja } from "./locales/ja";
import { ko } from "./locales/ko";
import { es } from "./locales/es";
import { fr } from "./locales/fr";
import { de } from "./locales/de";

export type { TranslationKey };

export const LANG_STORAGE_KEY = "tomo.lang";

export const SUPPORTED_LOCALES: ReadonlyArray<{
  code: LocaleCode;
  nativeName: string;
}> = [
  { code: "en", nativeName: "English" },
  { code: "zh-CN", nativeName: "简体中文" },
  { code: "zh-TW", nativeName: "繁體中文" },
  { code: "ja", nativeName: "日本語" },
  { code: "ko", nativeName: "한국어" },
  { code: "es", nativeName: "Español" },
  { code: "fr", nativeName: "Français" },
  { code: "de", nativeName: "Deutsch" },
];

const MESSAGES: Record<LocaleCode, Messages> = {
  en,
  "zh-CN": zhCN,
  "zh-TW": zhTW,
  ja,
  ko,
  es,
  fr,
  de,
};

export function isLanguageSetting(value: string): value is LanguageSetting {
  return (
    value === "auto" ||
    SUPPORTED_LOCALES.some((loc) => loc.code === value)
  );
}

export function resolveLocale(
  setting: LanguageSetting,
  navigatorLang?: string,
): LocaleCode {
  if (setting !== "auto") {
    return setting;
  }
  const raw = (
    navigatorLang ??
    (typeof navigator !== "undefined" ? navigator.language : "en")
  ).toLowerCase();

  if (
    raw.startsWith("zh-tw") ||
    raw.startsWith("zh-hk") ||
    raw.startsWith("zh-mo") ||
    raw.includes("hant")
  ) {
    return "zh-TW";
  }
  if (raw.startsWith("zh")) return "zh-CN";
  if (raw.startsWith("ja")) return "ja";
  if (raw.startsWith("ko")) return "ko";
  if (raw.startsWith("es")) return "es";
  if (raw.startsWith("fr")) return "fr";
  if (raw.startsWith("de")) return "de";
  return "en";
}

function readInitialLanguage(): LanguageSetting {
  try {
    const saved = window.localStorage.getItem(LANG_STORAGE_KEY);
    if (saved && isLanguageSetting(saved)) {
      return saved;
    }
  } catch {
    // Ignore storage errors.
  }
  return "auto";
}

export type TranslateFn = (
  key: TranslationKey,
  vars?: Record<string, string | number>,
) => string;

interface I18nContextValue {
  languageSetting: LanguageSetting;
  locale: LocaleCode;
  setLanguageSetting: (lang: LanguageSetting) => void;
  t: TranslateFn;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [languageSetting, setLanguageState] = useState<LanguageSetting>(() =>
    readInitialLanguage(),
  );

  const setLanguageSetting = useCallback((lang: LanguageSetting) => {
    setLanguageState(lang);
    try {
      window.localStorage.setItem(LANG_STORAGE_KEY, lang);
    } catch {
      // Ignore storage errors.
    }
  }, []);

  const locale = useMemo(
    () => resolveLocale(languageSetting),
    [languageSetting],
  );

  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);

  const t = useCallback<TranslateFn>(
    (key, vars) => {
      const table = MESSAGES[locale] ?? en;
      const template = table[key] ?? en[key] ?? key;
      if (!vars) return template;
      return template.replace(/\{(\w+)\}/g, (_, token: string) =>
        Object.prototype.hasOwnProperty.call(vars, token)
          ? String(vars[token])
          : `{${token}}`,
      );
    },
    [locale],
  );

  const value = useMemo<I18nContextValue>(
    () => ({
      languageSetting,
      locale,
      setLanguageSetting,
      t,
    }),
    [languageSetting, locale, setLanguageSetting, t],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const ctx = useContext(I18nContext);
  if (!ctx) {
    throw new Error("useI18n must be used within I18nProvider");
  }
  return ctx;
}

const STATE_KEY_MAP: Record<string, TranslationKey> = {
  blocked: "state.blocked",
  runnable: "state.runnable",
  running: "state.running",
  succeeded: "state.succeeded",
  integrated: "state.integrated",
  failed: "state.failed",
  cancelled: "state.cancelled",
  canceled: "state.cancelled",
  passed: "state.passed",
  rejected: "state.rejected",
  flaky: "state.flaky",
  notrun: "state.notRun",
  none: "state.none",
  candidateready: "state.candidateReady",
  waitinghuman: "state.waitingHuman",
  verifying: "state.verifying",
  confirmedstopped: "state.confirmedStopped",
  unknown: "state.unknown",
};

export function translateState(t: TranslateFn, rawState: string): string {
  const key = STATE_KEY_MAP[rawState.toLowerCase()];
  return key ? t(key) : rawState;
}

export function translateDriver(t: TranslateFn, rawDriver: string): string {
  const d = rawDriver.toLowerCase();
  if (d === "claude") return t("composer.driverClaude");
  if (d === "codex") return t("composer.driverCodex");
  if (d === "gemini") return t("composer.driverGemini");
  if (d === "opencode") return t("composer.driverOpenCode");
  if (d === "pi") return t("composer.driverPi");
  if (d === "cursor") return t("composer.driverCursor");
  if (d === "openai_api") return "OpenAI API";
  if (d === "anthropic_api") return "Anthropic API";
  if (d === "gemini_api") return "Gemini API";
  if (d === "deepseek_api") return "DeepSeek API";
  if (d === "compare") return t("driver.compare");
  if (d === "mock") return t("composer.driverMock");
  return rawDriver || t("common.unknown");
}
