import { createContext, useContext } from "react";
import { readPreference } from "../app/persistedPreference";
import type { SettingDefinition, SettingId } from "../generated/settings";
import ar from "./ar.json";
import de from "./de.json";
import en from "./en.json";
import es from "./es.json";
import fr from "./fr.json";
import ja from "./ja.json";
import ko from "./ko.json";
import pt from "./pt.json";
import zhCn from "./zh-CN.json";
import zhTw from "./zh-TW.json";

export const localeOptions = [
  { value: "ko", labelKey: "app.languageKo" },
  { value: "en", labelKey: "app.languageEn" },
  { value: "zh-CN", labelKey: "app.languageZhCn" },
  { value: "zh-TW", labelKey: "app.languageZhTw" },
  { value: "ja", labelKey: "app.languageJa" },
  { value: "fr", labelKey: "app.languageFr" },
  { value: "de", labelKey: "app.languageDe" },
  { value: "es", labelKey: "app.languageEs" },
  { value: "pt", labelKey: "app.languagePt" },
  { value: "ar", labelKey: "app.languageAr" },
] as const;

export type Locale = (typeof localeOptions)[number]["value"];
export type MessageKey = keyof typeof ko;
export type Variables = Record<string, string | number>;

export const catalogs: Record<Locale, Record<MessageKey, string>> = {
  ko,
  en,
  "zh-CN": zhCn,
  "zh-TW": zhTw,
  ja,
  fr,
  de,
  es,
  pt,
  ar,
};
export const localeStorageKey = "mactype-control-center.locale";

export function isLocale(value: string | null): value is Locale {
  return localeOptions.some((option) => option.value === value);
}

export function localeFromNavigator(language: string): Locale {
  const normalized = language.toLowerCase();
  if (normalized.startsWith("ko")) return "ko";
  if (normalized.startsWith("zh-hant") || /^zh-(tw|hk|mo)/u.test(normalized)) return "zh-TW";
  if (normalized.startsWith("zh")) return "zh-CN";
  const base = normalized.split("-")[0];
  return isLocale(base) ? base : "en";
}

export function initialLocale(): Locale {
  return readPreference<Locale>({
    key: localeStorageKey,
    query: "lang",
    parse: (raw) => isLocale(raw) ? raw : null,
    fallback: () => localeFromNavigator(navigator.language),
  });
}

export function formatMessage(message: string, variables?: Variables): string {
  if (!variables) return message;
  return message.replace(/\{(\w+)\}/g, (match, key: string) => String(variables[key] ?? match));
}

export interface I18nValue {
  locale: Locale;
  setLocale: (locale: Locale) => void;
  t: (key: MessageKey, variables?: Variables) => string;
}

export const I18nContext = createContext<I18nValue | null>(null);

export function useI18n(): I18nValue {
  const value = useContext(I18nContext);
  if (!value) throw new Error("useI18n must be used within I18nProvider");
  return value;
}

export function settingMessageKey(settingId: SettingId, field: "label" | "description"): MessageKey {
  return `settings.${settingId}.${field}`;
}

type SelectSetting = Extract<SettingDefinition, { control: "select" }>;
type OptionKeys = {
  [S in SelectSetting as S["id"]]: {
    [V in S["options"][number]["value"]]: `settings.${S["id"]}.option.${V}`;
  };
};

const optionKeys: Record<keyof OptionKeys, Record<number, MessageKey>> = {
  hinting_mode: {
    0: "settings.hinting_mode.option.0",
    1: "settings.hinting_mode.option.1",
    2: "settings.hinting_mode.option.2",
  },
  font_loader: {
    0: "settings.font_loader.option.0",
    1: "settings.font_loader.option.1",
  },
  font_link: {
    0: "settings.font_link.option.0",
    1: "settings.font_link.option.1",
    2: "settings.font_link.option.2",
  },
  bolder_mode: {
    0: "settings.bolder_mode.option.0",
    1: "settings.bolder_mode.option.1",
    2: "settings.bolder_mode.option.2",
  },
  gamma_mode: {
    [-1]: "settings.gamma_mode.option.-1",
    0: "settings.gamma_mode.option.0",
    1: "settings.gamma_mode.option.1",
    2: "settings.gamma_mode.option.2",
  },
  anti_alias_mode: {
    [-1]: "settings.anti_alias_mode.option.-1",
    0: "settings.anti_alias_mode.option.0",
    1: "settings.anti_alias_mode.option.1",
    2: "settings.anti_alias_mode.option.2",
    3: "settings.anti_alias_mode.option.3",
    4: "settings.anti_alias_mode.option.4",
    5: "settings.anti_alias_mode.option.5",
    6: "settings.anti_alias_mode.option.6",
  },
  lcd_filter: {
    0: "settings.lcd_filter.option.0",
    1: "settings.lcd_filter.option.1",
    2: "settings.lcd_filter.option.2",
    16: "settings.lcd_filter.option.16",
  },
  font_substitutes: {
    0: "settings.font_substitutes.option.0",
    1: "settings.font_substitutes.option.1",
    2: "settings.font_substitutes.option.2",
  },
  dw_rendering_mode: {
    0: "settings.dw_rendering_mode.option.0",
    1: "settings.dw_rendering_mode.option.1",
    2: "settings.dw_rendering_mode.option.2",
    3: "settings.dw_rendering_mode.option.3",
    4: "settings.dw_rendering_mode.option.4",
    5: "settings.dw_rendering_mode.option.5",
    6: "settings.dw_rendering_mode.option.6",
  },
} satisfies OptionKeys;

export function settingOptionMessageKey(settingId: keyof OptionKeys, value: number): MessageKey {
  return optionKeys[settingId][value];
}
