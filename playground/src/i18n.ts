// Tiny i18n layer for the playground.
//
// The UI strings live in `src/locales/*.ts` and each non-English catalog is
// typed against the English one, so missing keys are compile errors. Lesson
// prose lives in `src/locales/lessons.*.ts` keyed by lesson id; the starter
// programs themselves are language-independent and stay in `src/lessons.ts`.

import type { Lesson, LessonId, LessonText } from "./lessons";
import { en } from "./locales/en";
import type { MessageKey } from "./locales/en";
import { es } from "./locales/es";
import { esLessons } from "./locales/lessons.es";
import { ja } from "./locales/ja";
import { jaLessons } from "./locales/lessons.ja";
import { zhCN } from "./locales/zh-CN";
import { zhCNLessons } from "./locales/lessons.zh-CN";

export const LOCALES = ["en", "zh-CN", "ja", "es"] as const;
export type Locale = (typeof LOCALES)[number];

export const LOCALE_LABELS: Record<Locale, string> = {
  en: "English",
  "zh-CN": "简体中文",
  ja: "日本語",
  es: "Español",
};

type Catalog = Record<MessageKey, string>;
type LessonCatalog = Record<LessonId, LessonText>;

const catalogs: Record<Locale, Catalog> = {
  en,
  "zh-CN": zhCN,
  ja,
  es,
};

const lessonCatalogs: Record<Exclude<Locale, "en">, LessonCatalog> = {
  "zh-CN": zhCNLessons,
  ja: jaLessons,
  es: esLessons,
};

let currentLocale: Locale = "en";

export function isLocale(value: unknown): value is Locale {
  return typeof value === "string" && (LOCALES as readonly string[]).includes(value);
}

/**
 * Pick a supported locale from BCP 47 tags, most preferred first.
 * `zh-TW`, `zh-Hans` and plain `zh` all map to Simplified Chinese; regional
 * variants of ja/es/en map to their base catalog. Unsupported languages fall
 * through to English.
 */
export function detectLocale(candidates: readonly string[]): Locale {
  for (const candidate of candidates) {
    const tag = candidate.toLowerCase();
    if (tag.startsWith("zh")) {
      return "zh-CN";
    }
    if (tag.startsWith("ja")) {
      return "ja";
    }
    if (tag.startsWith("es")) {
      return "es";
    }
    if (tag.startsWith("en")) {
      return "en";
    }
  }
  return "en";
}

export function setLocale(locale: Locale): void {
  currentLocale = locale;
}

export function getLocale(): Locale {
  return currentLocale;
}

function interpolate(template: string, params?: Record<string, string | number>): string {
  if (params === undefined) {
    return template;
  }
  return template.replace(/\{(\w+)\}/g, (match, key: string) => {
    const value = params[key];
    return value === undefined ? match : String(value);
  });
}

export function t(key: MessageKey, params?: Record<string, string | number>): string {
  const template = catalogs[currentLocale][key] ?? en[key] ?? key;
  return interpolate(template, params);
}

/** plural forms we need: rows, columns, errors, warnings */
export type PluralStem = "rows" | "columns" | "errors" | "warnings";

export function tCount(
  stem: PluralStem,
  count: number,
  params?: Record<string, string | number>,
): string {
  const form = new Intl.PluralRules(currentLocale).select(count) === "one" ? "one" : "other";
  const key = `count.${stem}.${form}` as MessageKey;
  const template = catalogs[currentLocale][key] ?? en[key] ?? key;
  return interpolate(template, { count, ...params });
}

export function localizeLesson(lesson: Lesson, locale: Locale = currentLocale): LessonText {
  if (locale === "en") {
    return lesson;
  }
  return lessonCatalogs[locale][lesson.id] ?? lesson;
}

export type { MessageKey };
