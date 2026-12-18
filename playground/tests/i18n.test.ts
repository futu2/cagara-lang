import { afterAll, expect, test } from "bun:test";

import {
  LOCALES,
  detectLocale,
  isLocale,
  localizeLesson,
  setLocale,
  t,
  tCount,
} from "../src/i18n";
import { LESSONS } from "../src/lessons";

const original = "en";

afterAll(() => {
  setLocale(original);
});

test("detectLocale maps browser tags to the supported catalogs", () => {
  expect(detectLocale(["zh-CN"])).toBe("zh-CN");
  expect(detectLocale(["zh-Hans-SG"])).toBe("zh-CN");
  expect(detectLocale(["zh-TW"])).toBe("zh-CN");
  expect(detectLocale(["ja-JP", "en-US"])).toBe("ja");
  expect(detectLocale(["es-MX"])).toBe("es");
  expect(detectLocale(["en-GB"])).toBe("en");
  expect(detectLocale(["fr-FR", "ja"])).toBe("ja");
  expect(detectLocale(["fr-FR"])).toBe("en");
  expect(detectLocale([])).toBe("en");
});

test("isLocale accepts only the published locales", () => {
  for (const locale of LOCALES) {
    expect(isLocale(locale)).toBe(true);
  }
  expect(isLocale("fr")).toBe(false);
  expect(isLocale("zh")).toBe(false);
  expect(isLocale(undefined)).toBe(false);
});

test("interpolation and plural forms follow the active locale", () => {
  setLocale("en");
  expect(t("status.compilerReady", { version: "0.8.5" })).toBe("Compiler 0.8.5");
  expect(tCount("rows", 1)).toBe("1 row");
  expect(tCount("rows", 2)).toBe("2 rows");
  // @ts-expect-error unknown keys fall back to the key itself
  expect(t("missing-placeholder", { x: 1 })).toBe("missing-placeholder");

  setLocale("es");
  expect(tCount("rows", 1)).toBe("1 fila");
  expect(tCount("rows", 2)).toBe("2 filas");
  expect(tCount("errors", 1)).toBe("1 error");
  expect(tCount("errors", 2)).toBe("2 errores");

  setLocale("zh-CN");
  expect(tCount("rows", 1)).toBe("1 行");
  expect(tCount("rows", 5)).toBe("5 行");

  setLocale("ja");
  expect(tCount("columns", 3)).toBe("3 列");
  setLocale(original);
});

test("every locale has complete, non-empty UI strings", () => {
  for (const locale of LOCALES) {
    setLocale(locale);
    for (const key of [
      "meta.title",
      "hero.titleHtml",
      "hero.lede",
      "rail.progress",
      "workbench.run",
      "workbench.footnote",
      "sql.bootingBody",
      "results.previewOtherEngineBody",
      "engine.load.pgliteHtml",
      "data.intro",
    ] as const) {
      expect(t(key).length, `${locale} ${key}`).toBeGreaterThan(0);
    }
  }
  setLocale(original);
});

test("every lesson has translated prose in every non-English locale", () => {
  for (const locale of LOCALES) {
    for (const lesson of LESSONS) {
      const text = localizeLesson(lesson, locale);
      expect(text.navTitle.length, `${locale}/${lesson.id} navTitle`).toBeGreaterThan(0);
      expect(text.kicker.length, `${locale}/${lesson.id} kicker`).toBeGreaterThan(0);
      expect(text.title.length, `${locale}/${lesson.id} title`).toBeGreaterThan(0);
      expect(text.body, `${locale}/${lesson.id} body`).toContain("<p>");
      expect(text.tryIt.length, `${locale}/${lesson.id} tryIt`).toBeGreaterThan(0);
      if (locale !== "en") {
        // A translated lesson must not silently fall back to English prose.
        expect(text.title, `${locale}/${lesson.id} title untranslated`).not.toBe(lesson.title);
        expect(text.body, `${locale}/${lesson.id} body untranslated`).not.toBe(lesson.body);
      }
    }
  }
});
