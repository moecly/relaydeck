import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import type { ReactNode } from "react";

export type Language = "en" | "zh-CN";

const LANGUAGE_KEY = "relaydeck.lang";

type Variables = Record<string, string | number>;

function initialLanguage(): Language {
  if (typeof window === "undefined") return "en";
  try {
    const stored = window.localStorage.getItem(LANGUAGE_KEY);
    const language = stored === "zh-CN" ? "zh-CN" : "en";
    if (typeof document !== "undefined") {
      document.documentElement.lang = language;
    }
    return language;
  } catch {
    return "en";
  }
}

function interpolate(template: string, variables?: Variables) {
  if (!variables) return template;
  return template.replace(/\{(\w+)\}/g, (match, key: string) =>
    key in variables ? String(variables[key]) : match,
  );
}

export function translate(
  language: Language,
  english: string,
  chinese: string,
  variables?: Variables,
) {
  return interpolate(language === "zh-CN" ? chinese : english, variables);
}

interface I18nValue {
  language: Language;
  setLanguage: (language: Language) => void;
  toggleLanguage: () => void;
  t: (english: string, chinese: string, variables?: Variables) => string;
}

const I18nContext = createContext<I18nValue | null>(null);

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [language, setLanguageState] = useState<Language>(initialLanguage);

  useEffect(() => {
    document.documentElement.lang = language;
    try {
      localStorage.setItem(LANGUAGE_KEY, language);
    } catch {
      // Language still applies for this session when storage is unavailable.
    }
  }, [language]);

  const setLanguage = useCallback((next: Language) => {
    setLanguageState(next);
  }, []);

  const toggleLanguage = useCallback(() => {
    setLanguageState((current) => (current === "en" ? "zh-CN" : "en"));
  }, []);

  const value = useMemo<I18nValue>(
    () => ({
      language,
      setLanguage,
      toggleLanguage,
      t: (english, chinese, variables) =>
        translate(language, english, chinese, variables),
    }),
    [language, setLanguage, toggleLanguage],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  const value = useContext(I18nContext);
  if (!value) throw new Error("useI18n must be used inside LanguageProvider");
  return value;
}
