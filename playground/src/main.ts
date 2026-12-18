import "./styles.css";

import { CompilerClient } from "./compiler";
import { DATASET_TABLES } from "./dataset";
import { DuckDbClient } from "./duckdb";
import { createCodeEditor } from "./editor";
import {
  LOCALES,
  LOCALE_LABELS,
  detectLocale,
  isLocale,
  localizeLesson,
  setLocale,
  t,
  tCount,
} from "./i18n";
import type { Locale, MessageKey } from "./i18n";
import { DEFAULT_LESSON_ID, LESSONS, lessonById, lessonIndexById } from "./lessons";
import { cleanSql, escapeHtml, formatDuration, highlightSql, parseDiagnostics } from "./lib";
import { PGliteClient } from "./pglite";
import { DIALECTS, ENGINES } from "./types";
import type {
  AnalyzeOutcome,
  BootStatus,
  DatabaseClient,
  DatabaseInfo,
  DatabaseProgress,
  Dialect,
  Diagnostic,
  Engine,
  LspDiagnostic,
  PaneTab,
  QueryResult,
  ResultTable,
} from "./types";

const REPO_URL = "https://github.com/futu2/cagara-lang";
const GUIDE_URL = `${REPO_URL}/blob/master/docs/LEARN.md`;
const STORAGE_KEY = "cagara-playground:v1";

const DIALECT_LABELS: Record<Dialect, string> = {
  duckdb: "DuckDB (live)",
  ansi: "ANSI SQL",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  mysql: "MySQL",
  tsql: "SQL Server (T-SQL)",
  bigquery: "BigQuery",
  snowflake: "Snowflake",
  trino: "Trino",
  presto: "Presto",
  athena: "Athena",
  spark: "Spark",
  databricks: "Databricks",
  starrocks: "StarRocks",
  redshift: "Redshift",
  oracle: "Oracle",
  hive: "Hive",
  clickhouse: "ClickHouse",
};

const ENGINE_LABELS: Record<Engine, string> = {
  duckdb: "DuckDB",
  pglite: "PGlite",
};

const ENGINE_DIALECT: Record<Engine, Dialect> = {
  duckdb: "duckdb",
  pglite: "postgres",
};

const ICONS = {
  play: `<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path fill="currentColor" d="M3.5 2.2a.6.6 0 0 1 .9-.52l8.4 5.28a.6.6 0 0 1 0 1.02L4.4 13.26a.6.6 0 0 1-.9-.52V2.2Z"/></svg>`,
  copy: `<svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" d="M5.5 5.5h6.8v6.8H5.5z"/><path fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" d="M3.8 10.4H3a.6.6 0 0 1-.6-.6V3.7a.6.6 0 0 1 .6-.6h6.1a.6.6 0 0 1 .6.6v.8"/></svg>`,
  arrowRight: `<svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M2.8 8h10.4M9 3.8 13.2 8 9 12.2"/></svg>`,
  chevronDown: `<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="m4 6 4 4 4-4"/></svg>`,
  book: `<svg viewBox="0 0 20 20" width="18" height="18" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" d="M3 4.2c1.8-.8 3.6-.8 5.3 0v11c-1.7-.8-3.5-.8-5.3 0v-11Zm6.7 0c1.8-.8 3.6-.8 5.3 0v11c-1.7-.8-3.5-.8-5.3 0v-11Z"/></svg>`,
  code: `<svg viewBox="0 0 20 20" width="18" height="18" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="m7 6-4 4 4 4m6-8 4 4-4 4M11.5 4l-3 12"/></svg>`,
  database: `<svg viewBox="0 0 20 20" width="18" height="18" aria-hidden="true"><ellipse cx="10" cy="5" rx="5.5" ry="2.3" fill="none" stroke="currentColor" stroke-width="1.5"/><path fill="none" stroke="currentColor" stroke-width="1.5" d="M4.5 5v5c0 1.3 2.5 2.3 5.5 2.3s5.5-1 5.5-2.3V5m-11 5v5c0 1.3 2.5 2.3 5.5 2.3s5.5-1 5.5-2.3v-5"/></svg>`,
} as const;

interface StoredState {
  lessonId: string;
  dialect: Dialect;
  engine: Engine;
  locale: Locale;
  codeByLesson: Record<string, string>;
  completed: string[];
}

interface AppState {
  lessonId: string;
  code: string;
  codeByLesson: Record<string, string>;
  completed: Set<string>;
  dialect: Dialect;
  engine: Engine;
  locale: Locale;
  tab: PaneTab;
}

interface EngineRuntime {
  client: DatabaseClient;
  status: BootStatus;
  progress: number;
  info: DatabaseInfo | null;
}

type CompileState =
  | { status: "booting" }
  | { status: "compiling"; sql: string | null }
  | { status: "ok"; sql: string; diagnostics: Diagnostic[]; durationMs: number }
  | { status: "empty"; diagnostics: Diagnostic[]; durationMs: number }
  | { status: "error"; diagnostics: Diagnostic[]; durationMs: number }
  | { status: "fatal"; error: string };

type RunState =
  | { status: "idle" }
  | { status: "running"; table: ResultTable | null; elapsedMs: number | null }
  | { status: "ok"; table: ResultTable; elapsedMs: number }
  | { status: "error"; table: null; elapsedMs: number | null; error: string }
  | { status: "unavailable" };

interface DataState {
  status: "idle" | "loading" | "ok" | "error";
  tables: Map<string, ResultTable>;
  error: string | null;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isDialect(value: unknown): value is Dialect {
  return typeof value === "string" && (DIALECTS as readonly string[]).includes(value);
}

function isEngine(value: unknown): value is Engine {
  return typeof value === "string" && (ENGINES as readonly string[]).includes(value);
}

/** The in-page engine that can execute SQL for a target dialect, if any. */
function engineForDialect(dialect: Dialect): Engine | null {
  if (dialect === "duckdb") {
    return "duckdb";
  }
  if (dialect === "postgres") {
    return "pglite";
  }
  return null;
}

function dialectForEngine(engine: Engine): Dialect {
  return ENGINE_DIALECT[engine];
}

function describeEngineInfo(engine: Engine, info: DatabaseInfo): string {
  if (engine === "pglite") {
    return `PGlite ${info.version}${info.serverVersion ? ` · PostgreSQL ${info.serverVersion}` : ""}`;
  }
  return `DuckDB ${info.version}`;
}

function browserLocale(): Locale {
  if (typeof navigator === "undefined") {
    return "en";
  }
  const languages = [...(navigator.languages ?? []), navigator.language].filter(
    (tag): tag is string => typeof tag === "string" && tag.length > 0,
  );
  return detectLocale(languages);
}

function loadStored(): StoredState {
  const fallback: StoredState = {
    lessonId: DEFAULT_LESSON_ID,
    dialect: "duckdb",
    engine: "duckdb",
    locale: browserLocale(),
    codeByLesson: {},
    completed: [],
  };
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === null) {
      return fallback;
    }
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) {
      return fallback;
    }
    const record = parsed as Record<string, unknown>;
    const lessonId =
      typeof record.lessonId === "string" && LESSONS.some((lesson) => lesson.id === record.lessonId)
        ? record.lessonId
        : DEFAULT_LESSON_ID;
    const dialect = isDialect(record.dialect) ? record.dialect : "duckdb";
    const engine = isEngine(record.engine) ? record.engine : "duckdb";
    const locale = isLocale(record.locale) ? record.locale : browserLocale();
    const codeByLesson: Record<string, string> = {};
    if (typeof record.codeByLesson === "object" && record.codeByLesson !== null) {
      for (const lesson of LESSONS) {
        const value = (record.codeByLesson as Record<string, unknown>)[lesson.id];
        if (typeof value === "string") {
          codeByLesson[lesson.id] = value;
        }
      }
    }
    const completed = Array.isArray(record.completed)
      ? record.completed.filter(
          (id): id is string => typeof id === "string" && LESSONS.some((lesson) => lesson.id === id),
        )
      : [];
    return { lessonId, dialect, engine, locale, codeByLesson, completed };
  } catch {
    return fallback;
  }
}

function snapshotHtml(): string {
  return `
    <div class="page" id="top">
      <header class="topbar">
        <a class="brand" href="#top" aria-label="Cagara Playground">
          <span class="brand-mark" aria-hidden="true">&amp;</span>
          <span class="brand-word">cagara</span>
          <span class="brand-tag">playground</span>
        </a>
        <nav class="topnav" aria-label="Project links" data-i18n-aria="nav.projectLinks">
          <a href="${GUIDE_URL}" target="_blank" rel="noreferrer"><span data-i18n="nav.guide">Language guide</span> <span aria-hidden="true">↗</span></a>
          <a href="${REPO_URL}" target="_blank" rel="noreferrer"><span data-i18n="nav.github">GitHub</span> <span aria-hidden="true">↗</span></a>
        </nav>
        <div class="topbar-tools">
          <div class="locale-shell">
            <select id="locale-select" aria-label="Language" data-i18n-aria="nav.languageAria"></select>
            <span class="select-chevron" aria-hidden="true">${ICONS.chevronDown}</span>
          </div>
          <div class="boot-status" aria-label="Runtime status" data-i18n-aria="workbench.statusAria">
            <div class="status-pill" id="compiler-status" data-state="loading" role="status">
              <span class="status-dot" aria-hidden="true"></span>
              <span id="compiler-status-label">Compiler</span>
            </div>
            <div class="status-pill" id="engine-status" data-state="loading" role="status">
              <span class="status-dot" aria-hidden="true"></span>
              <span id="engine-status-label">Database</span>
            </div>
          </div>
        </div>
      </header>

      <main class="layout">
        <aside class="guide" aria-label="Interactive tutorial" data-i18n-aria="workbench.guideAria">
          <section class="hero">
            <div class="hero-badge"><span class="pulse" aria-hidden="true"></span><span data-i18n="hero.badge">Runs entirely in your browser</span></div>
            <h1 data-i18n-html="hero.titleHtml"><span>SQL you can</span> <em>type-check.</em></h1>
            <p class="hero-lede" data-i18n="hero.lede">Cagara is a small typed query language that compiles to SQL. Write a pipeline, let the compiler catch mistakes before a database does, and run it against DuckDB or PGlite — all inside this page.</p>
            <div class="hero-meta">
              <span data-i18n="hero.metaLessons">8 lessons</span><span data-i18n="hero.metaTime">~10 minutes</span><span data-i18n="hero.metaInstall">nothing to install</span>
            </div>
            <a class="hero-jump" href="#workbench"><span data-i18n="hero.jump">Open the playground</span> <span class="jump-arrow" aria-hidden="true">↓</span></a>
          </section>

          <nav class="lesson-nav" aria-label="Lessons" data-i18n-aria="rail.lessons">
            <div class="rail-head">
              <span class="eyebrow" data-i18n="rail.lessons">Lessons</span>
              <span class="progress-label" id="progress-label"></span>
            </div>
            <div class="rail" id="lesson-rail"></div>
            <div class="progress-track" aria-hidden="true"><div class="progress-fill" id="progress-fill"></div></div>
          </nav>

          <article class="lesson" id="lesson-article" aria-live="polite">
            <div class="lesson-kicker" id="lesson-kicker"></div>
            <h2 id="lesson-title"></h2>
            <div class="lesson-body" id="lesson-body"></div>
            <div class="try-it">
              <span class="try-label" data-i18n="try.label">Try it</span>
              <div class="try-copy" id="lesson-try"></div>
            </div>
            <div class="lesson-actions">
              <button type="button" class="btn-quiet" id="prev-lesson">← Previous</button>
              <button type="button" class="btn-dark" id="next-lesson"><span>Next lesson</span>${ICONS.arrowRight}</button>
            </div>
            <p class="lesson-foot"><span data-i18n="lesson.footPrompt">Want the whole language in one place?</span> <a href="${GUIDE_URL}" target="_blank" rel="noreferrer"><span data-i18n="lesson.footLink">Read the guide</span> ↗</a></p>
          </article>
        </aside>

        <section class="workbench" id="workbench" aria-label="Playground" data-i18n-aria="workbench.workbenchAria">
          <div class="workbench-bar">
            <div class="file-pill">
              <span class="file-dot" aria-hidden="true"></span>
              <span class="file-name">query.cagara</span>
              <span class="save-state" id="save-state">saved locally</span>
            </div>
            <div class="run-controls">
              <span class="target-label" id="engine-label" data-i18n="workbench.engine">Engine</span>
              <div class="engine-switch" id="engine-switch" role="group" aria-labelledby="engine-label" data-i18n-aria="workbench.engineGroupAria">
                <button type="button" class="engine-option" data-engine="duckdb" aria-pressed="false" title="In-page DuckDB" data-i18n-title="workbench.engineDuckdbTitle">DuckDB</button>
                <button type="button" class="engine-option" data-engine="pglite" aria-pressed="false" title="In-page PGlite (PostgreSQL)" data-i18n-title="workbench.enginePgliteTitle">PGlite</button>
              </div>
              <label class="target-label" for="dialect" data-i18n="workbench.target">Target</label>
              <div class="select-shell">
                <select id="dialect" aria-label="SQL dialect target" data-i18n-aria="workbench.targetAria" title="SQL dialect to compile to. Live results run when the target matches the selected engine." data-i18n-title="workbench.targetTitle"></select>
                <span class="select-chevron" aria-hidden="true">${ICONS.chevronDown}</span>
              </div>
              <button type="button" class="run-btn" id="run-button" title="Compile and run (Ctrl or ⌘ + Enter in the editor)" data-i18n-title="workbench.runTitle">
                ${ICONS.play}
                <span data-i18n="workbench.run">Run</span>
                <kbd id="run-kbd"></kbd>
              </button>
            </div>
          </div>

          <div class="panes">
            <section class="pane editor-pane" aria-label="Cagara source editor" data-i18n-aria="workbench.editorAria">
              <header class="pane-head">
                <div class="pane-head-left">
                  <span class="pane-title" data-i18n="workbench.editorTitle">Editor</span>
                  <span class="pane-tag">Cagara LSP</span>
                </div>
                <div class="compile-meta" id="compile-meta" role="status"></div>
              </header>
              <div class="editor-host" id="editor-host"></div>
              <footer class="pane-foot">
                <span class="editor-hint" data-i18n="workbench.editorHint">Live LSP · errors as you type · live results in-page</span>
                <button type="button" class="text-btn" id="reset-code" data-i18n="workbench.resetLesson">Reset lesson</button>
              </footer>
            </section>

            <section class="pane output-pane" aria-label="Compiler output" data-i18n-aria="workbench.outputAria">
              <header class="pane-head output-head">
                <div class="tabs" role="tablist" aria-label="Output views" data-i18n-aria="workbench.tabsAria">
                  <button type="button" class="tab" id="tab-sql" role="tab" data-tab="sql" aria-controls="output-body">
                    <span data-i18n="workbench.tabSql">SQL</span> <span class="tab-dot" aria-hidden="true"></span>
                  </button>
                  <button type="button" class="tab" id="tab-results" role="tab" data-tab="results" aria-controls="output-body">
                    <span data-i18n="workbench.tabResults">Results</span> <span class="tab-count" id="results-count"></span>
                  </button>
                  <button type="button" class="tab" id="tab-data" role="tab" data-tab="data" aria-controls="output-body">
                    <span data-i18n="workbench.tabData">Data</span>
                  </button>
                </div>
                <div class="output-actions" id="output-actions"></div>
              </header>
              <div class="output-body" id="output-body" role="tabpanel" tabindex="0"></div>
            </section>
          </div>

          <p class="footnote" data-i18n="workbench.footnote">
            Everything on this page — the Cagara compiler, DuckDB and PGlite — runs as WebAssembly in your browser.
            The compiler is the same module the Cagara VS Code extension ships. No server, no account,
            no queries leaving this tab.
          </p>
        </section>
      </main>
    </div>
  `;
}

function byId<T extends HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (element === null) {
    throw new Error(`playground: missing element #${id}`);
  }
  return element as T;
}

const app = document.getElementById("app");
if (app === null) {
  throw new Error("playground: missing #app");
}

const stored = loadStored();
setLocale(stored.locale);
const initialLesson = lessonById(stored.lessonId);
const state: AppState = {
  lessonId: initialLesson.id,
  code: stored.codeByLesson[initialLesson.id] ?? initialLesson.code,
  codeByLesson: stored.codeByLesson,
  completed: new Set(stored.completed),
  dialect: stored.dialect,
  engine: stored.engine,
  locale: stored.locale,
  tab: "results",
};

app.innerHTML = snapshotHtml();

const editorHost = byId<HTMLDivElement>("editor-host");
const railEl = byId<HTMLDivElement>("lesson-rail");
const progressLabel = byId<HTMLSpanElement>("progress-label");
const progressFill = byId<HTMLDivElement>("progress-fill");
const lessonKicker = byId<HTMLDivElement>("lesson-kicker");
const lessonTitle = byId<HTMLHeadingElement>("lesson-title");
const lessonBody = byId<HTMLDivElement>("lesson-body");
const lessonTry = byId<HTMLDivElement>("lesson-try");
const prevButton = byId<HTMLButtonElement>("prev-lesson");
const nextButton = byId<HTMLButtonElement>("next-lesson");
const dialectSelect = byId<HTMLSelectElement>("dialect");
const runButton = byId<HTMLButtonElement>("run-button");
const runKbd = byId<HTMLElement>("run-kbd");
const saveStateEl = byId<HTMLSpanElement>("save-state");
const resetCodeButton = byId<HTMLButtonElement>("reset-code");
const localeSelect = byId<HTMLSelectElement>("locale-select");
const compilerStatusEl = byId<HTMLDivElement>("compiler-status");
const compilerStatusLabel = byId<HTMLSpanElement>("compiler-status-label");
const engineStatusEl = byId<HTMLDivElement>("engine-status");
const engineStatusLabel = byId<HTMLSpanElement>("engine-status-label");
const engineSwitchEl = byId<HTMLDivElement>("engine-switch");
const compileMetaEl = byId<HTMLDivElement>("compile-meta");
const tabsEl = document.querySelector<HTMLDivElement>(".tabs");
const outputActionsEl = byId<HTMLDivElement>("output-actions");
const outputBodyEl = byId<HTMLDivElement>("output-body");
const resultsCountEl = byId<HTMLSpanElement>("results-count");

if (tabsEl === null) {
  throw new Error("playground: missing tab list");
}

for (const locale of LOCALES) {
  const option = document.createElement("option");
  option.value = locale;
  option.textContent = LOCALE_LABELS[locale];
  localeSelect.append(option);
}
localeSelect.value = state.locale;
applyStaticTranslations();

let compile: CompileState = { status: "booting" };
let run: RunState = { status: "idle" };
let compilerStatus: BootStatus = { state: "loading" };
const engineRuntimes: Partial<Record<Engine, EngineRuntime>> = {};
let compileRevision = 0;
let compileTimer: number | null = null;
let saveTimer: number | null = null;
let progressFrame: number | null = null;
let autoSwitchedToSql = false;
let dataState: DataState = { status: "idle", tables: new Map(), error: null };

// Created before the editor so completion and hover callbacks can close over
// the one worker that also runs the CLI compiler.
const compilerWasmUrl = new URL("compiler/cagara.wasm", document.baseURI).href;
const compilerWorkerUrl = new URL("assets/compiler.worker.js", document.baseURI).href;
const compiler = new CompilerClient(compilerWasmUrl, compilerWorkerUrl);

const editor = createCodeEditor({
  parent: editorHost,
  initialCode: state.code,
  ariaLabel: t("workbench.editorAria"),
  onChange(code) {
    state.code = code;
    state.codeByLesson[state.lessonId] = code;
    scheduleCompile();
    markSaving();
  },
  onRun() {
    void compileAndRun();
  },
  lsp: {
    async complete(source, position) {
      try {
        const result = await compiler.complete(source, state.dialect, position);
        return result.items;
      } catch {
        return [];
      }
    },
    async hover(source, position) {
      try {
        const result = await compiler.hover(source, state.dialect, position);
        return result.value;
      } catch {
        return null;
      }
    },
  },
});

// ---------------------------------------------------------------------------
// Persistence.

function persist(): void {
  try {
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        lessonId: state.lessonId,
        dialect: state.dialect,
        engine: state.engine,
        locale: state.locale,
        codeByLesson: state.codeByLesson,
        completed: [...state.completed],
      } satisfies StoredState),
    );
    saveStateEl.textContent = t("workbench.saved");
  } catch {
    saveStateEl.textContent = t("workbench.notSaved");
  }
}

function markSaving(): void {
  saveStateEl.textContent = t("workbench.saving");
  if (saveTimer !== null) {
    window.clearTimeout(saveTimer);
  }
  saveTimer = window.setTimeout(() => {
    saveTimer = null;
    persist();
  }, 450);
}

// ---------------------------------------------------------------------------
// Localization.

/**
 * Re-apply the static chrome from the catalogs. Elements opt in with
 * `data-i18n` (textContent), `data-i18n-html` (trusted static markup),
 * `data-i18n-title` (attribute) or `data-i18n-aria` (attribute).
 * Dynamic panels re-render through `render*` below.
 */
function applyStaticTranslations(): void {
  document.documentElement.lang = state.locale;
  document.title = t("meta.title");
  const meta = document.querySelector<HTMLMetaElement>('meta[name="description"]');
  if (meta !== null) {
    meta.content = t("meta.description");
  }
  for (const element of document.querySelectorAll<HTMLElement>("[data-i18n]")) {
    element.textContent = t(element.dataset.i18n as MessageKey);
  }
  for (const element of document.querySelectorAll<HTMLElement>("[data-i18n-html]")) {
    element.innerHTML = t(element.dataset.i18nHtml as MessageKey);
  }
  for (const element of document.querySelectorAll<HTMLElement>("[data-i18n-title]")) {
    element.title = t(element.dataset.i18nTitle as MessageKey);
  }
  for (const element of document.querySelectorAll<HTMLElement>("[data-i18n-aria]")) {
    element.setAttribute("aria-label", t(element.dataset.i18nAria as MessageKey));
  }
}

/** Switch the whole page to the language already stored in `state.locale`. */
function applyLocale(): void {
  setLocale(state.locale);
  localeSelect.value = state.locale;
  persist();
  applyStaticTranslations();
  editor.setAriaLabel(t("workbench.editorAria"));
  renderEngineControl();
  renderLesson();
  renderRail();
  renderProgress();
  renderStatusPills();
  renderCompilerMeta();
  renderOutput();
}

// ---------------------------------------------------------------------------
// Rendering: tutorial.

function renderLesson(): void {
  const lesson = lessonById(state.lessonId);
  const text = localizeLesson(lesson);
  const index = lessonIndexById(state.lessonId);
  lessonKicker.textContent = text.kicker;
  lessonTitle.textContent = text.title;
  lessonBody.innerHTML = text.body;
  lessonTry.innerHTML = text.tryIt;
  prevButton.disabled = index === 0;
  nextButton.disabled = index === LESSONS.length - 1;
  prevButton.textContent = t("lesson.previous");
  nextButton.innerHTML =
    index === LESSONS.length - 1
      ? `<span>${escapeHtml(t("lesson.last"))}</span>`
      : `<span>${escapeHtml(t("lesson.next"))}</span>${ICONS.arrowRight}`;
}

function renderRail(): void {
  railEl.innerHTML = LESSONS.map((lesson, index) => {
    const current = lesson.id === state.lessonId;
    const complete = state.completed.has(lesson.id);
    const text = localizeLesson(lesson);
    const label = t("rail.lessonAria", {
      number: index + 1,
      title: text.navTitle,
      completed: complete ? t("rail.completedSuffix") : "",
    });
    return `
      <button type="button"
        class="rail-step${current ? " is-current" : ""}${complete ? " is-complete" : ""}"
        data-lesson="${lesson.id}"
        aria-label="${escapeHtml(label)}"
        title="${escapeHtml(text.navTitle)}"
        ${current ? 'aria-current="step"' : ""}>
        <span class="rail-num">${index + 1}</span>
        ${complete ? '<span class="rail-check" aria-hidden="true">✓</span>' : ""}
      </button>
    `;
  }).join("");
}

function renderProgress(): void {
  const done = state.completed.size;
  const total = LESSONS.length;
  progressLabel.textContent =
    done === total ? t("rail.allComplete") : t("rail.progress", { done, total });
  progressFill.style.width = `${(done / total) * 100}%`;
}

// ---------------------------------------------------------------------------
// Rendering: status, compile metadata, output header.

function renderStatusPills(): void {
  compilerStatusEl.dataset.state = compilerStatus.state;
  if (compilerStatus.state === "loading") {
    compilerStatusLabel.textContent = t("status.compilerBooting");
    compilerStatusEl.title = t("status.compilerBootingTitle");
  } else if (compilerStatus.state === "ready") {
    compilerStatusLabel.textContent = t("status.compilerReady", { version: compilerStatus.detail });
    compilerStatusEl.title = t("status.compilerReadyTitle", { version: compilerStatus.detail });
  } else {
    compilerStatusLabel.textContent = t("status.compilerOffline");
    compilerStatusEl.title = compilerStatus.detail;
  }

  const runtime = engineRuntimes[state.engine];
  const engineStatus = runtime?.status ?? { state: "loading" as const };
  const engineName = ENGINE_LABELS[state.engine];
  engineStatusEl.dataset.state = engineStatus.state;
  if (engineStatus.state === "loading") {
    const pct = Math.round((runtime?.progress ?? 0) * 100);
    engineStatusLabel.textContent =
      pct > 0
        ? t("status.engineLoadingPct", { engine: engineName, pct })
        : t("status.engineLoading", { engine: engineName });
    engineStatusEl.title =
      pct > 0
        ? t("status.engineLoadingPctTitle", { engine: engineName, pct })
        : t("status.engineLoadingTitle", { engine: engineName });
  } else if (engineStatus.state === "ready") {
    engineStatusLabel.textContent = t("status.engineReady", {
      engine: engineName,
      version: engineStatus.detail,
    });
    engineStatusEl.title = t("status.engineReadyTitle", {
      name: runtime?.info
        ? describeEngineInfo(state.engine, runtime.info)
        : `${engineName} ${engineStatus.detail}`,
    });
  } else {
    engineStatusLabel.textContent = t("status.engineOffline", { engine: engineName });
    engineStatusEl.title = engineStatus.detail;
  }
}

function renderEngineControl(): void {
  for (const button of engineSwitchEl.querySelectorAll<HTMLButtonElement>("[data-engine]")) {
    const active = button.dataset.engine === state.engine;
    button.classList.toggle("is-active", active);
    button.setAttribute("aria-pressed", String(active));
  }
}

function renderCompilerMeta(): void {
  let html = "";
  switch (compile.status) {
    case "booting":
      html = `<span class="meta-spinner" aria-hidden="true"></span><span>${escapeHtml(t("compile.booting"))}</span>`;
      break;
    case "compiling":
      html = `<span class="meta-spinner" aria-hidden="true"></span><span>${escapeHtml(t("compile.compiling"))}</span>`;
      break;
    case "ok": {
      const warnings = compile.diagnostics.filter((diagnostic) => diagnostic.severity === "warning").length;
      html = `<span class="meta-dot is-ok" aria-hidden="true"></span><span>${escapeHtml(t("compile.compiledIn", { time: formatDuration(compile.durationMs) }))}</span>`;
      if (warnings > 0) {
        html += `<span class="meta-warning">· ${escapeHtml(tCount("warnings", warnings))}</span>`;
      }
      break;
    }
    case "empty":
      html = `<span class="meta-dot is-idle" aria-hidden="true"></span><span>${escapeHtml(t("compile.noMain"))}</span>`;
      break;
    case "error": {
      const errors = compile.diagnostics.filter((diagnostic) => diagnostic.severity === "error").length;
      html = `<span class="meta-dot is-error" aria-hidden="true"></span><span>${escapeHtml(errors > 0 ? tCount("errors", errors) : t("compile.failed"))}</span>`;
      break;
    }
    case "fatal":
      html = `<span class="meta-dot is-error" aria-hidden="true"></span><span>${escapeHtml(t("compile.unavailable"))}</span>`;
      break;
  }
  compileMetaEl.innerHTML = html;
}

function renderOutputHead(): void {
  for (const tab of tabsEl!.querySelectorAll<HTMLButtonElement>(".tab")) {
    const active = tab.dataset.tab === state.tab;
    tab.classList.toggle("is-active", active);
    tab.setAttribute("aria-selected", String(active));
    tab.tabIndex = active ? 0 : -1;
  }
  const sqlTab = byId<HTMLButtonElement>("tab-sql");
  sqlTab.classList.toggle("has-error", compile.status === "error" || compile.status === "fatal");
  sqlTab.classList.toggle("is-pending", compile.status === "compiling");
  sqlTab.setAttribute(
    "aria-label",
    compile.status === "error" || compile.status === "fatal"
      ? t("workbench.tabSqlErrorAria")
      : t("workbench.tabSql"),
  );

  if (run.status === "ok" && run.table !== null) {
    resultsCountEl.textContent = String(run.table.rows.length);
    resultsCountEl.hidden = false;
  } else {
    resultsCountEl.textContent = "";
    resultsCountEl.hidden = true;
  }
}

function renderOutputActions(): void {
  if (state.tab === "sql") {
    const disabled = compile.status === "ok" ? "" : " disabled";
    outputActionsEl.innerHTML = `
      <button type="button" class="ghost-btn" data-action="copy-sql"${disabled}>
        ${ICONS.copy}<span>${escapeHtml(t("workbench.copySql"))}</span>
      </button>
    `;
  } else if (state.tab === "results") {
    outputActionsEl.innerHTML = `<span class="engine-chip"><span class="engine-dot" aria-hidden="true"></span>${escapeHtml(t("workbench.engineInPage", { engine: ENGINE_LABELS[state.engine] }))}</span>`;
  } else {
    outputActionsEl.innerHTML = `<span class="engine-chip"><span class="engine-dot" aria-hidden="true"></span>${escapeHtml(t("workbench.publicSchema"))}</span>`;
  }
}

// ---------------------------------------------------------------------------
// Rendering: output panels.

function loadingCard(title: string, descriptionHtml: string, progress: number | null = null): string {
  const pct = progress === null ? null : Math.max(0, Math.min(100, Math.round(progress * 100)));
  return `
    <div class="state-panel state-loading">
      <div class="spinner" aria-hidden="true"></div>
      <h3>${escapeHtml(title)}</h3>
      <p>${descriptionHtml}</p>
      ${
        pct === null
          ? ""
          : `<div class="load-row"><div class="load-track" role="progressbar" aria-label="${escapeHtml(t("loadingProgressAria"))}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}"><div class="load-fill" style="width:${pct}%"></div></div><span class="load-pct">${pct}%</span></div>`
      }
    </div>
  `;
}

function statePanel(icon: keyof typeof ICONS, title: string, descriptionHtml: string, extraHtml = ""): string {
  return `
    <div class="state-panel">
      <div class="state-icon" aria-hidden="true">${ICONS[icon]}</div>
      <h3>${escapeHtml(title)}</h3>
      <p>${descriptionHtml}</p>
      ${extraHtml}
    </div>
  `;
}

function renderDiagnostics(diagnostics: Diagnostic[]): string {
  if (diagnostics.length === 0) {
    return "";
  }
  return `<div class="diagnostics">${diagnostics
    .map((diagnostic) => {
      const snippet = diagnostic.raw.split("\n").slice(1).join("\n").trim();
      const severityLabel =
        diagnostic.severity === "error"
          ? t("diag.error")
          : diagnostic.severity === "warning"
            ? t("diag.warning")
            : t("diag.info");
      const location =
        diagnostic.line !== null
          ? `<span class="diag-loc">${escapeHtml(
              diagnostic.column !== null
                ? t("diag.location", { line: diagnostic.line, column: diagnostic.column })
                : t("diag.line", { line: diagnostic.line }),
            )}</span>`
          : "";
      return `
        <article class="diagnostic is-${diagnostic.severity}">
          <header class="diag-head">
            <span class="diag-badge">${escapeHtml(severityLabel)}</span>
            ${location}
          </header>
          <div class="diag-message">${escapeHtml(diagnostic.message)}</div>
          ${snippet.length > 0 ? `<pre class="diag-snippet">${escapeHtml(snippet)}</pre>` : ""}
        </article>
      `;
    })
    .join("")}</div>`;
}

function tableHtml(table: ResultTable): string {
  const head = table.columns
    .map(
      (column) => `
        <th scope="col" class="align-${column.align}">
          <span class="th-name">${escapeHtml(column.name)}</span>
          <span class="th-type">${escapeHtml(column.type)}</span>
        </th>
      `,
    )
    .join("");
  const body = table.rows
    .map((row, rowIndex) => {
      const cells = row
        .map((cell, columnIndex) => {
          const column = table.columns[columnIndex]!;
          if (cell === null) {
            return `<td class="align-${column.align} cell-null">NULL</td>`;
          }
          if (cell === "") {
            return `<td class="align-${column.align} cell-empty">""</td>`;
          }
          return `<td class="align-${column.align}" title="${escapeHtml(cell)}">${escapeHtml(cell)}</td>`;
        })
        .join("");
      return `<tr><td class="row-index" aria-hidden="true">${rowIndex + 1}</td>${cells}</tr>`;
    })
    .join("");
  return `
    <div class="table-wrap">
      <table class="result-table">
        <thead><tr><th class="row-index" scope="col">#</th>${head}</tr></thead>
        <tbody>${body}</tbody>
      </table>
    </div>
  `;
}

function sqlPanelHtml(): string {
  switch (compile.status) {
    case "booting":
      return loadingCard(t("sql.bootingTitle"), t("sql.bootingBody"));
    case "compiling":
      if (compile.sql === null) {
        return loadingCard(t("sql.compilingTitle"), t("sql.compilingBody"));
      }
      return sqlContentHtml(compile.sql, null, true);
    case "ok":
      return (
        sqlContentHtml(compile.sql, compile.durationMs, false) +
        renderDiagnostics(compile.diagnostics.filter((diagnostic) => diagnostic.severity === "warning"))
      );
    case "empty":
      return statePanel("code", t("sql.emptyTitle"), t("sql.emptyBody"));
    case "error":
      return `
        <div class="panel-content panel-error">
          <div class="error-head">
            <span class="error-badge">${escapeHtml(t("sql.errorBadge"))}</span>
            <span class="error-sub">${escapeHtml(t("sql.errorSub"))}</span>
          </div>
          ${renderDiagnostics(compile.diagnostics)}
        </div>
      `;
    case "fatal":
      return statePanel(
        "code",
        t("sql.fatalTitle"),
        `${escapeHtml(t("sql.fatalReload"))} <span class="state-detail">${escapeHtml(compile.error)}</span>`,
      );
  }
}

function sqlContentHtml(sql: string, durationMs: number | null, pending: boolean): string {
  return `
    <div class="panel-content${pending ? " is-pending" : ""}">
      <div class="panel-summary">
        <span class="chip ${pending ? "chip-amber" : "chip-green"}">${escapeHtml(pending ? t("sql.chipCompiling") : t("sql.chipCompiled"))}</span>
        <span class="summary-item">${escapeHtml(t("sql.target"))} <strong>${escapeHtml(DIALECT_LABELS[state.dialect])}</strong></span>
        ${durationMs === null ? "" : `<span class="dot-sep">·</span><span>${formatDuration(durationMs)}</span>`}
        <span class="summary-branch">main</span>
      </div>
      <pre class="sql-code" tabindex="0"><code>${highlightSql(sql)}</code></pre>
    </div>
  `;
}

function resultsContentHtml(
  table: ResultTable,
  elapsedMs: number | null,
  pending: boolean,
  sourceLabel: string,
): string {
  const rowCount = table.rows.length;
  return `
    <div class="panel-content${pending ? " is-pending" : ""}">
      <div class="result-summary">
        <span class="result-count">${escapeHtml(tCount("rows", rowCount))}</span>
        <span class="dot-sep">·</span><span>${escapeHtml(tCount("columns", table.columns.length))}</span>
        ${elapsedMs === null ? "" : `<span class="dot-sep">·</span><span>${formatDuration(elapsedMs)}</span>`}
        <span class="result-source">${escapeHtml(sourceLabel)}</span>
      </div>
      ${tableHtml(table)}
      ${rowCount === 0 ? `<p class="table-empty">${escapeHtml(t("results.noRows"))}</p>` : ""}
    </div>
  `;
}

function engineLoadDescriptionHtml(engine: Engine): string {
  return engine === "duckdb" ? t("engine.load.duckdbHtml") : t("engine.load.pgliteHtml");
}

function resultsPanelHtml(): string {
  const engine = state.engine;
  const engineName = ENGINE_LABELS[engine];
  const runtime = engineRuntimes[engine];
  const engineStatus = runtime?.status ?? { state: "loading" as const };
  const engineProgress = runtime?.progress ?? 0;

  if (compile.status === "booting") {
    if (engineStatus.state === "loading") {
      return loadingCard(
        t("results.bootBothTitle", { engine: engineName }),
        t("results.bootBothBody", { engine: engineName }),
        engineProgress > 0 ? engineProgress : null,
      );
    }
    return loadingCard(
      t("results.bootCompilerTitle"),
      t("results.bootCompilerBody", { engine: engineName }),
    );
  }

  if (compile.status === "fatal") {
    return statePanel("code", t("results.fatalTitle"), t("results.fatalBody"));
  }

  if (compile.status === "error") {
    return statePanel(
      "code",
      t("results.waitingTitle"),
      t("results.waitingBody"),
      `<button type="button" class="btn-dark small" data-action="show-sql">${escapeHtml(t("results.viewError"))}</button>`,
    );
  }

  if (compile.status === "compiling") {
    if (run.status === "ok" && run.table !== null) {
      return resultsContentHtml(run.table, run.elapsedMs, true, t("results.updating"));
    }
    if (engineStatus.state === "loading" && compilerStatus.state === "loading") {
      return loadingCard(
        t("results.bootBothTitle", { engine: engineName }),
        t("results.bootBothTableBody"),
        engineProgress > 0 ? engineProgress : null,
      );
    }
    return loadingCard(
      t("sql.compilingTitle"),
      t("results.compilingBody", { engine: engineName }),
    );
  }

  if (compile.status === "empty") {
    return statePanel("code", t("results.emptyTitle"), t("results.emptyBody"));
  }

  // compile.status === "ok": can the selected engine run this target's SQL?
  const targetEngine = engineForDialect(state.dialect);
  const targetLabel = DIALECT_LABELS[state.dialect];
  if (targetEngine === null) {
    return statePanel(
      "database",
      t("results.previewTitle", { target: targetLabel }),
      t("results.previewNoEngineBody", {
        target: escapeHtml(targetLabel),
        engine: escapeHtml(engineName),
      }),
      `<button type="button" class="btn-dark small" data-action="match-target">${escapeHtml(t("results.switchTarget", { engine: engineName }))}</button>`,
    );
  }
  if (targetEngine !== engine) {
    const otherName = ENGINE_LABELS[targetEngine];
    return statePanel(
      "database",
      t("results.previewTitle", { target: targetLabel }),
      t("results.previewOtherEngineBody", {
        target: escapeHtml(targetLabel),
        engine: escapeHtml(engineName),
        other: escapeHtml(otherName),
      }),
      `<button type="button" class="btn-dark small" data-action="use-target-engine">${escapeHtml(t("results.runWith", { other: otherName }))}</button>`,
    );
  }

  switch (run.status) {
    case "ok":
      return resultsContentHtml(
        run.table,
        run.elapsedMs,
        false,
        t("workbench.engineInPage", { engine: engineName }),
      );
    case "running":
      if (run.table !== null) {
        return resultsContentHtml(run.table, run.elapsedMs, true, t("results.running"));
      }
      if (engineStatus.state === "loading") {
        return loadingCard(
          t("results.startEngineTitle", { engine: engineName }),
          `${escapeHtml(t("results.startEngineLead"))} ${engineLoadDescriptionHtml(engine)}`,
          engineProgress > 0 ? engineProgress : null,
        );
      }
      if (engineStatus.state === "error") {
        return statePanel(
          "database",
          t("results.engineCouldNotStartTitle", { engine: engineName }),
          `${escapeHtml(t("results.engineCouldNotStartBody", { engine: engineName }))} <span class="state-detail">${escapeHtml(engineStatus.detail)}</span>`,
        );
      }
      return loadingCard(
        t("results.runningTitle", { engine: engineName }),
        t("results.runningBody"),
      );
    case "error":
      return statePanel(
        "database",
        t("results.errorTitle", { engine: engineName }),
        `<span class="state-detail">${escapeHtml(run.error)}</span>`,
        `<button type="button" class="btn-dark small" data-action="show-sql">${escapeHtml(t("results.viewSql"))}</button>`,
      );
    case "unavailable":
    case "idle":
      return loadingCard(
        t("results.runningTitle", { engine: engineName }),
        t("results.runningBody"),
      );
  }
}

function dataPanelHtml(): string {
  const engine = state.engine;
  const engineName = ENGINE_LABELS[engine];
  const runtime = engineRuntimes[engine];
  const engineStatus = runtime?.status ?? { state: "loading" as const };
  const engineProgress = runtime?.progress ?? 0;

  if (engineStatus.state === "error") {
    return statePanel(
      "database",
      t("results.engineCouldNotStartTitle", { engine: engineName }),
      `${escapeHtml(t("data.engineErrorBody"))} <span class="state-detail">${escapeHtml(engineStatus.detail)}</span>`,
    );
  }
  if (dataState.status === "idle" || dataState.status === "loading") {
    return loadingCard(
      t("data.loadingTitle"),
      t("data.loadingBody", { engine: escapeHtml(engineName) }),
      engineStatus.state === "loading" ? engineProgress : null,
    );
  }
  if (dataState.status === "error") {
    return statePanel(
      "database",
      t("data.errorTitle"),
      `<span class="state-detail">${escapeHtml(dataState.error ?? t("data.errorFallback"))}</span>`,
      `<button type="button" class="btn-dark small" data-action="reload-data">${escapeHtml(t("data.retry"))}</button>`,
    );
  }

  const tables = DATASET_TABLES.map((table) => {
    const result = dataState.tables.get(table.qualified);
    if (result === undefined) {
      return "";
    }
    const description =
      table.name === "users"
        ? t("data.usersDescription")
        : table.name === "orders"
          ? t("data.ordersDescription")
          : table.description;
    return `
      <section class="data-table">
        <header class="data-table-head">
          <div>
            <h3>${escapeHtml(table.qualified)}</h3>
            <p>${escapeHtml(description)}</p>
          </div>
          <span class="data-count">${escapeHtml(tCount("rows", result.rows.length))}</span>
        </header>
        ${tableHtml(result)}
      </section>
    `;
  }).join("");

  const info = runtime?.info ?? null;
  return `
    <div class="panel-content data-panel">
      <div class="panel-summary">
        <span class="chip chip-blue">${escapeHtml(t("data.chip", { engine: engineName }))}</span>
        <span class="summary-item">${escapeHtml(info === null ? engineName : describeEngineInfo(engine, info))}</span>
        <span class="summary-item">${escapeHtml(t("data.seeded"))}</span>
      </div>
      <p class="data-intro">${escapeHtml(t("data.intro"))}</p>
      ${tables}
    </div>
  `;
}

function renderOutput(): void {
  renderOutputHead();
  renderOutputActions();
  outputBodyEl.setAttribute("aria-labelledby", `tab-${state.tab}`);
  if (state.tab === "sql") {
    outputBodyEl.innerHTML = sqlPanelHtml();
  } else if (state.tab === "results") {
    outputBodyEl.innerHTML = resultsPanelHtml();
  } else {
    outputBodyEl.innerHTML = dataPanelHtml();
  }
}

// ---------------------------------------------------------------------------
// Compiler + database engine flow.

/**
 * Create (once) and return the runtime for an in-page engine.
 *
 * Engines are lazy: DuckDB and PGlite each load only when selected, so the
 * default boot does not download PGlite's ~15 MB of Postgres assets. The
 * runtime records loading/ready/error state in one place; rendering reads it
 * without starting work.
 */
function ensureEngine(engine: Engine): EngineRuntime {
  const existing = engineRuntimes[engine];
  if (existing !== undefined) {
    return existing;
  }

  const runtime: EngineRuntime = {
    client: null as unknown as DatabaseClient,
    status: { state: "loading" },
    progress: 0,
    info: null,
  };
  // Publish before constructing the client: a synchronous progress callback
  // still finds the runtime in the map.
  engineRuntimes[engine] = runtime;

  const onProgress = (progress: DatabaseProgress): void => {
    runtime.progress = progress.total > 0 ? Math.min(1, progress.loaded / progress.total) : 0;
    if (state.engine !== engine || runtime.status.state !== "loading" || progressFrame !== null) {
      return;
    }
    progressFrame = requestAnimationFrame(() => {
      progressFrame = null;
      if (state.engine !== engine || runtime.status.state !== "loading") {
        return;
      }
      renderStatusPills();
      if (state.tab !== "sql") {
        renderOutput();
      }
    });
  };

  runtime.client =
    engine === "duckdb"
      ? new DuckDbClient(onProgress)
      : new PGliteClient(
          {
            workerUrl: new URL("assets/pglite.worker.js", document.baseURI).href,
            wasmUrl: new URL("pglite/pglite.wasm", document.baseURI).href,
            initdbUrl: new URL("pglite/initdb.wasm", document.baseURI).href,
            dataUrl: new URL("pglite/pglite.data", document.baseURI).href,
          },
          onProgress,
        );

  runtime.client
    .ready()
    .then((info) => {
      runtime.info = info;
      runtime.progress = 1;
      runtime.status = { state: "ready", detail: info.version };
      if (state.engine === engine) {
        renderStatusPills();
        renderOutput();
        if (state.tab === "data" && dataState.status === "idle") {
          void ensureDataPreview();
        }
      }
    })
    .catch((error: unknown) => {
      runtime.status = { state: "error", detail: errorText(error) };
      if (state.engine === engine) {
        renderStatusPills();
        renderOutput();
      }
    });

  return runtime;
}

function markComplete(lessonId: string): void {
  if (state.completed.has(lessonId)) {
    return;
  }
  state.completed.add(lessonId);
  renderRail();
  renderProgress();
  persist();
}

/**
 * Editor diagnostics come from `cagara lsp`. If the LSP session itself failed,
 * the CLI diagnostics (line/column pairs from stderr) still give the editor an
 * approximate range to underline, so errors do not disappear just because the
 * protocol layer had a bad day.
 */
function cliDiagnosticsToInline(diagnostics: Diagnostic[], source: string): LspDiagnostic[] {
  const lines = source.split("\n");
  return diagnostics.map((diagnostic) => {
    const lineIndex =
      diagnostic.line !== null
        ? Math.max(0, Math.min(lines.length - 1, diagnostic.line - 1))
        : 0;
    const text = lines[lineIndex] ?? "";
    let start = diagnostic.column !== null ? Math.max(0, Math.min(text.length, diagnostic.column - 1)) : 0;
    let end = start;
    while (end < text.length && /[A-Za-z0-9_]/.test(text[end] ?? "")) {
      end++;
    }
    if (end === start) {
      end = Math.min(text.length, start + 1);
      if (end === start && start > 0) {
        start -= 1;
      }
    }
    return {
      range: {
        start: { line: lineIndex, character: start },
        end: { line: lineIndex, character: end },
      },
      severity: diagnostic.severity,
      code: null,
      source: "cagara",
      message: diagnostic.message,
    };
  });
}

function inlineDiagnosticsFor(
  outcome: AnalyzeOutcome,
  cliDiagnostics: Diagnostic[],
  source: string,
): LspDiagnostic[] {
  if (outcome.diagnostics.length > 0) {
    return outcome.diagnostics;
  }
  if (outcome.lspError !== null) {
    // The CLI still knows what is wrong; show that in the editor meanwhile.
    return cliDiagnosticsToInline(cliDiagnostics, source);
  }
  // If the LSP published nothing but the CLI did (a compile error, or a
  // warning), underline the CLI's own diagnostics so the editor is not silent.
  if (cliDiagnostics.length > 0) {
    return cliDiagnosticsToInline(cliDiagnostics, source);
  }
  return [];
}

function scheduleCompile(): void {
  if (compileTimer !== null) {
    window.clearTimeout(compileTimer);
  }
  compileTimer = window.setTimeout(() => {
    compileTimer = null;
    void compileAndRun();
  }, 260);
}

async function compileAndRun(): Promise<void> {
  const revision = ++compileRevision;
  if (compileTimer !== null) {
    window.clearTimeout(compileTimer);
    compileTimer = null;
  }

  const previousSql =
    compile.status === "ok" || compile.status === "compiling" ? compile.sql : null;
  compile = { status: "compiling", sql: previousSql };
  renderCompilerMeta();
  renderOutput();

  let outcome: AnalyzeOutcome;
  try {
    await compiler.ready;
    if (revision !== compileRevision) {
      return;
    }
    const source = state.code;
    const dialect = state.dialect;
    const engine = state.engine;
    outcome = await compiler.analyze(source, dialect);
    if (compileTimer !== null) {
      // A keystroke arrived while the request was in flight; its debounce will
      // start the compile for the newer text.
      return;
    }
    if (
      revision !== compileRevision ||
      state.code !== source ||
      state.dialect !== dialect ||
      state.engine !== engine
    ) {
      return;
    }
    await applyCompileOutcome(outcome, revision, source, dialect);
  } catch (error) {
    if (revision !== compileRevision) {
      return;
    }
    compile = { status: "fatal", error: errorText(error) };
    run = { status: "idle" };
    editor.setDiagnostics([]);
    if (state.tab === "results") {
      state.tab = "sql";
      autoSwitchedToSql = true;
    }
    renderCompilerMeta();
    renderOutput();
  }
}

async function applyCompileOutcome(
  outcome: AnalyzeOutcome,
  revision: number,
  source: string,
  dialect: Dialect,
): Promise<void> {
  const diagnostics = parseDiagnostics(outcome.stderr);
  // Inline errors come from the real language server. The error cards in the
  // SQL tab keep the CLI's richer source excerpts.
  editor.setDiagnostics(inlineDiagnosticsFor(outcome, diagnostics, source));

  if (!outcome.ok) {
    compile = { status: "error", diagnostics, durationMs: outcome.durationMs };
    run = { status: "idle" };
    if (state.tab === "results") {
      state.tab = "sql";
      autoSwitchedToSql = true;
    }
    renderCompilerMeta();
    renderOutput();
    return;
  }

  const sql = cleanSql(outcome.stdout);
  if (sql.length === 0) {
    compile = { status: "empty", diagnostics, durationMs: outcome.durationMs };
    run = { status: "idle" };
    renderCompilerMeta();
    renderOutput();
    return;
  }

  compile = { status: "ok", sql, diagnostics, durationMs: outcome.durationMs };
  markComplete(state.lessonId);

  if (autoSwitchedToSql && state.tab === "sql") {
    state.tab = "results";
    autoSwitchedToSql = false;
  }

  const targetEngine = engineForDialect(dialect);
  if (targetEngine === null || targetEngine !== state.engine) {
    run = { status: "unavailable" };
    renderCompilerMeta();
    renderOutput();
    return;
  }

  const engine = state.engine;
  const runtime = ensureEngine(engine);
  const previousTable = run.status === "ok" || run.status === "running" ? run.table : null;
  const previousElapsed = run.status === "ok" ? run.elapsedMs : null;
  run = { status: "running", table: previousTable, elapsedMs: previousElapsed };
  renderCompilerMeta();
  renderOutput();

  const result: QueryResult = await runtime.client.query(sql);
  if (
    revision !== compileRevision ||
    state.code !== source ||
    state.dialect !== dialect ||
    state.engine !== engine
  ) {
    return;
  }
  if (result.ok && result.table !== null) {
    run = { status: "ok", table: result.table, elapsedMs: result.elapsedMs };
  } else {
    run = {
      status: "error",
      table: null,
      elapsedMs: result.elapsedMs,
      error:
        result.error ??
        t("results.engineFailedNoMessage", { engine: ENGINE_LABELS[engine] }),
    };
  }
  renderOutput();
}

function setTab(tab: PaneTab): void {
  if (state.tab === tab) {
    return;
  }
  state.tab = tab;
  autoSwitchedToSql = false;
  renderOutput();
  if (tab === "data") {
    void ensureDataPreview();
  }
}

async function ensureDataPreview(): Promise<void> {
  if (dataState.status === "loading" || dataState.status === "ok") {
    return;
  }
  const engine = state.engine;
  const runtime = ensureEngine(engine);
  dataState = { status: "loading", tables: dataState.tables, error: null };
  if (state.tab === "data") {
    renderOutput();
  }
  try {
    const tables = new Map<string, ResultTable>();
    for (const table of DATASET_TABLES) {
      const result = await runtime.client.query(`SELECT * FROM ${table.qualified} ORDER BY 1`);
      if (state.engine !== engine) {
        return;
      }
      if (!result.ok || result.table === null) {
        throw new Error(result.error ?? t("data.queryFailed", { table: table.qualified }));
      }
      tables.set(table.qualified, result.table);
    }
    if (state.engine !== engine) {
      return;
    }
    dataState = { status: "ok", tables, error: null };
  } catch (error) {
    if (state.engine !== engine) {
      return;
    }
    dataState = { status: "error", tables: new Map(), error: errorText(error) };
  }
  if (state.tab === "data" && state.engine === engine) {
    renderOutput();
  }
}

// ---------------------------------------------------------------------------
// Actions.

/**
 * Choose the in-page database. Switching engines also points the compile
 * target at that engine's dialect (DuckDB or PostgreSQL), because picking a
 * backend is a request to run queries there; the target selector can still be
 * changed afterwards to preview any other dialect.
 */
function selectEngine(engine: Engine): void {
  if (!isEngine(engine)) {
    return;
  }
  const nextDialect = dialectForEngine(engine);
  if (state.engine === engine && state.dialect === nextDialect) {
    return;
  }
  const changedEngine = state.engine !== engine;
  state.engine = engine;
  state.dialect = nextDialect;
  dialectSelect.value = nextDialect;
  if (changedEngine) {
    // The cached tables and any previous result belong to the old engine.
    dataState = { status: "idle", tables: new Map(), error: null };
    run = { status: "idle" };
  }
  ensureEngine(engine);
  persist();
  renderEngineControl();
  renderStatusPills();
  renderOutput();
  void compileAndRun();
  if (state.tab === "data") {
    void ensureDataPreview();
  }
}

function selectLesson(lessonId: string): void {
  if (!LESSONS.some((lesson) => lesson.id === lessonId)) {
    return;
  }
  state.lessonId = lessonId;
  const lesson = lessonById(lessonId);
  const code = state.codeByLesson[lessonId] ?? lesson.code;
  state.code = code;
  editor.setCode(code);
  autoSwitchedToSql = false;
  // The Data tab is a reference view, not a place a lesson result can appear.
  // Moving to another lesson should show that lesson's results rather than
  // leaving the sample tables on screen with no visible change.
  if (state.tab === "data") {
    state.tab = "results";
  }
  renderLesson();
  renderRail();
  renderProgress();
  renderOutput();
  persist();
  void compileAndRun();
}

function resetLesson(): void {
  const lesson = lessonById(state.lessonId);
  state.code = lesson.code;
  state.codeByLesson[lesson.id] = lesson.code;
  editor.setCode(lesson.code);
  persist();
  void compileAndRun();
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    try {
      const area = document.createElement("textarea");
      area.value = text;
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      const copied = document.execCommand("copy");
      area.remove();
      return copied;
    } catch {
      return false;
    }
  }
}

railEl.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-lesson]");
  if (button?.dataset.lesson !== undefined) {
    selectLesson(button.dataset.lesson);
  }
});

prevButton.addEventListener("click", () => {
  const index = lessonIndexById(state.lessonId);
  if (index > 0) {
    selectLesson(LESSONS[index - 1]!.id);
  }
});

nextButton.addEventListener("click", () => {
  const index = lessonIndexById(state.lessonId);
  if (index < LESSONS.length - 1) {
    selectLesson(LESSONS[index + 1]!.id);
  }
});

resetCodeButton.addEventListener("click", resetLesson);
runButton.addEventListener("click", () => {
  void compileAndRun();
});

tabsEl.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-tab]");
  const tab = button?.dataset.tab;
  if (tab === "sql" || tab === "results" || tab === "data") {
    setTab(tab);
  }
});

tabsEl.addEventListener("keydown", (event) => {
  if (event.key !== "ArrowRight" && event.key !== "ArrowLeft" && event.key !== "Home" && event.key !== "End") {
    return;
  }
  const buttons = [...tabsEl.querySelectorAll<HTMLButtonElement>(".tab")];
  const index = buttons.findIndex((button) => button.dataset.tab === state.tab);
  let next = index;
  if (event.key === "ArrowRight") {
    next = (index + 1) % buttons.length;
  } else if (event.key === "ArrowLeft") {
    next = (index - 1 + buttons.length) % buttons.length;
  } else if (event.key === "Home") {
    next = 0;
  } else if (event.key === "End") {
    next = buttons.length - 1;
  }
  const target = buttons[next];
  if (target === undefined) {
    return;
  }
  event.preventDefault();
  const tab = target.dataset.tab;
  if (tab === "sql" || tab === "results" || tab === "data") {
    setTab(tab);
    target.focus();
  }
});

outputActionsEl.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-action]");
  if (button === null) {
    return;
  }
  const action = button.dataset.action;
  if (action === "copy-sql") {
    if (compile.status !== "ok") {
      return;
    }
    const sql = compile.sql;
    void copyText(sql).then((copied) => {
      if (!button.isConnected) {
        return;
      }
      const label = button.querySelector("span");
      if (label !== null) {
        label.textContent = copied ? t("workbench.copied") : t("workbench.copyFailed");
      }
      button.classList.toggle("is-done", copied);
      window.setTimeout(() => {
        if (button.isConnected) {
          renderOutputActions();
        }
      }, 1600);
    });
  }
});

outputBodyEl.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-action]");
  if (button === null) {
    return;
  }
  const action = button.dataset.action;
  if (action === "show-sql") {
    setTab("sql");
  } else if (action === "match-target") {
    const target = dialectForEngine(state.engine);
    state.dialect = target;
    dialectSelect.value = target;
    persist();
    void compileAndRun();
  } else if (action === "use-target-engine") {
    const targetEngine = engineForDialect(state.dialect);
    if (targetEngine !== null) {
      selectEngine(targetEngine);
    }
  } else if (action === "reload-data") {
    dataState = { status: "idle", tables: new Map(), error: null };
    void ensureDataPreview();
  }
});

engineSwitchEl.addEventListener("click", (event) => {
  const button = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-engine]");
  if (button?.dataset.engine !== undefined) {
    selectEngine(button.dataset.engine as Engine);
  }
});

localeSelect.addEventListener("change", () => {
  const value = localeSelect.value;
  if (!isLocale(value)) {
    return;
  }
  state.locale = value;
  applyLocale();
});

dialectSelect.addEventListener("change", () => {
  const value = dialectSelect.value;
  if (!isDialect(value)) {
    return;
  }
  state.dialect = value;
  persist();
  void compileAndRun();
});

document.addEventListener("keydown", (event) => {
  if (!(event.metaKey || event.ctrlKey) || event.key !== "Enter") {
    return;
  }
  const target = event.target;
  if (target instanceof Node && editor.view.dom.contains(target)) {
    // CodeMirror's own keymap handles the shortcut inside the editor.
    return;
  }
  event.preventDefault();
  void compileAndRun();
});

// ---------------------------------------------------------------------------
// Boot.

for (const dialect of DIALECTS) {
  const option = document.createElement("option");
  option.value = dialect;
  option.textContent = DIALECT_LABELS[dialect];
  dialectSelect.appendChild(option);
}
dialectSelect.value = state.dialect;

const isMac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
runKbd.textContent = isMac ? "⌘↵" : "Ctrl↵";

// Start loading the selected engine before the first render so the status
// pill and Results loading card have a runtime to describe.
ensureEngine(state.engine);
renderEngineControl();
renderLesson();
renderRail();
renderProgress();
renderStatusPills();
renderCompilerMeta();
renderOutput();

compiler.ready
  .then((info) => {
    compilerStatus = { state: "ready", detail: info.version };
    renderStatusPills();
    if (compile.status === "booting") {
      void compileAndRun();
    }
  })
  .catch((error: unknown) => {
    compilerStatus = { state: "error", detail: errorText(error) };
    compile = { status: "fatal", error: errorText(error) };
    run = { status: "idle" };
    editor.setDiagnostics([]);
    if (state.tab === "results") {
      state.tab = "sql";
      autoSwitchedToSql = true;
    }
    renderStatusPills();
    renderCompilerMeta();
    renderOutput();
  });

// Fonts can change the editor's line metrics after CodeMirror's first measure.
void document.fonts?.ready.then(() => {
  editor.view.requestMeasure();
});
