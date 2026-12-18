// English UI messages. Every other locale is typed against this object, so a
// missing translation is a TypeScript error rather than an English fallback
// discovered at runtime.
//
// Keys ending in `Html` contain the markup the surrounding template uses; the
// playground only ever inserts them from this static catalog, with dynamic
// values escaped by the caller. All other values are plain text and go through
// `textContent`, `title` or `aria-label`.

export const en = {
  "meta.title": "Cagara Playground — SQL you can type-check",
  "meta.description":
    "Cagara Playground: a typed query language that compiles to SQL. Learn it in an interactive tutorial while the compiler, DuckDB and PGlite run entirely in your browser.",

  "nav.guide": "Language guide",
  "nav.github": "GitHub",
  "nav.languageAria": "Language",
  "nav.projectLinks": "Project links",

  "hero.badge": "Runs entirely in your browser",
  "hero.titleHtml": "SQL you can <em>type-check.</em>",
  "hero.lede":
    "Cagara is a small typed query language that compiles to SQL. Write a pipeline, let the compiler catch mistakes before a database does, and run it against DuckDB or PGlite — all inside this page.",
  "hero.metaLessons": "8 lessons",
  "hero.metaTime": "~10 minutes",
  "hero.metaInstall": "nothing to install",
  "hero.jump": "Open the playground",

  "rail.lessons": "Lessons",
  "rail.progress": "{done} of {total} complete",
  "rail.allComplete": "All lessons complete",
  "rail.completedSuffix": ", completed",
  "rail.lessonAria": "Lesson {number}: {title}{completed}",
  "try.label": "Try it",
  "lesson.previous": "← Previous",
  "lesson.next": "Next lesson",
  "lesson.last": "Last lesson",
  "lesson.footPrompt": "Want the whole language in one place?",
  "lesson.footLink": "Read the guide",

  "workbench.saved": "saved locally",
  "workbench.statusAria": "Runtime status",
  "workbench.saving": "saving…",
  "workbench.notSaved": "not saved",
  "workbench.engine": "Engine",
  "workbench.engineGroupAria": "In-page database engine",
  "workbench.engineDuckdbTitle": "In-page DuckDB",
  "workbench.enginePgliteTitle": "In-page PGlite (PostgreSQL)",
  "workbench.target": "Target",
  "workbench.targetAria": "SQL dialect target",
  "workbench.targetTitle":
    "SQL dialect to compile to. Live results run when the target matches the selected engine.",
  "workbench.run": "Run",
  "workbench.runTitle": "Compile and run (Ctrl or ⌘ + Enter in the editor)",
  "workbench.editorTitle": "Editor",
  "workbench.editorHint": "Live LSP · errors as you type · live results in-page",
  "workbench.resetLesson": "Reset lesson",
  "workbench.tabSql": "SQL",
  "workbench.tabSqlErrorAria": "SQL, compile error",
  "workbench.tabResults": "Results",
  "workbench.tabData": "Data",
  "workbench.tabsAria": "Output views",
  "workbench.outputAria": "Compiler output",
  "workbench.editorAria": "Cagara source editor",
  "workbench.guideAria": "Interactive tutorial",
  "workbench.workbenchAria": "Playground",
  "workbench.publicSchema": "public schema",
  "workbench.copySql": "Copy SQL",
  "workbench.copied": "Copied",
  "workbench.copyFailed": "Copy failed",
  "workbench.engineInPage": "{engine} · in page",
  "workbench.footnote":
    "Everything on this page — the Cagara compiler, DuckDB and PGlite — runs as WebAssembly in your browser. The compiler is the same module the Cagara VS Code extension ships. No server, no account, no queries leaving this tab.",

  "loadingProgressAria": "Download progress",

  "status.compilerBooting": "Compiler booting",
  "status.compilerReady": "Compiler {version}",
  "status.compilerOffline": "Compiler offline",
  "status.compilerBootingTitle": "Downloading and compiling cagara.wasm",
  "status.compilerReadyTitle": "Cagara {version} running as WebAssembly in this page",
  "status.engineLoading": "{engine} loading",
  "status.engineLoadingPct": "{engine} {pct}%",
  "status.engineLoadingTitle": "Loading {engine}",
  "status.engineLoadingPctTitle": "Loading {engine} ({pct}%)",
  "status.engineReady": "{engine} {version}",
  "status.engineReadyTitle": "{name} running in a Web Worker in this page",
  "status.engineOffline": "{engine} offline",

  "compile.booting": "Booting compiler…",
  "compile.compiling": "Compiling…",
  "compile.compiledIn": "Compiled in {time}",
  "compile.noMain": "No main definition",
  "compile.failed": "Compile failed",
  "compile.unavailable": "Compiler unavailable",

  "count.rows.one": "{count} row",
  "count.rows.other": "{count} rows",
  "count.columns.one": "{count} column",
  "count.columns.other": "{count} columns",
  "count.errors.one": "{count} error",
  "count.errors.other": "{count} errors",
  "count.warnings.one": "{count} warning",
  "count.warnings.other": "{count} warnings",

  "sql.bootingTitle": "Booting the Cagara compiler",
  "sql.bootingBody":
    "Downloading and compiling the 8 MB WebAssembly module once. It stays in this tab for every edit and is cached after the first visit.",
  "sql.compilingTitle": "Compiling your query",
  "sql.compilingBody": "The compiler is parsing, type-checking and lowering the pipeline to SQL.",
  "sql.emptyTitle": "No main definition",
  "sql.emptyBody":
    "A Cagara file compiles its <code>main</code> definition. Add one at the end — for example <code>main = people</code> — and the SQL will appear here.",
  "sql.errorBadge": "Compile error",
  "sql.errorSub":
    "The compiler stopped before SQL generation. Fix it and the SQL and results will update.",
  "sql.fatalTitle": "The compiler could not start",
  "sql.fatalReload": "Reload the page to try again.",
  "sql.chipCompiling": "Compiling…",
  "sql.chipCompiled": "Compiled",
  "sql.target": "target",

  "diag.error": "error",
  "diag.warning": "warning",
  "diag.info": "info",
  "diag.location": "line {line}, column {column}",
  "diag.line": "line {line}",

  "results.fatalTitle": "Results are unavailable",
  "results.fatalBody":
    "The compiler could not start, so there is no SQL to run yet. Reload the page to try again.",
  "results.waitingTitle": "Waiting for a valid query",
  "results.waitingBody":
    "The compiler is not producing SQL right now. Fix the error, or open the SQL tab to read the diagnostic.",
  "results.viewError": "View compiler error",
  "results.emptyTitle": "Nothing to run yet",
  "results.emptyBody":
    "Add a <code>main = …</code> definition to the file and its result will appear here.",
  "results.previewTitle": "Previewing {target}",
  "results.previewNoEngineBody":
    "The SQL in the SQL tab is compiled for <strong>{target}</strong>. Live results are in-page through <strong>{engine}</strong>, so switch the target to {engine} to execute this query.",
  "results.previewOtherEngineBody":
    "The SQL is compiled for <strong>{target}</strong>, but the selected engine is <strong>{engine}</strong>. Switch to <strong>{other}</strong> to execute it.",
  "results.switchTarget": "Switch target to {engine}",
  "results.runWith": "Run with {other}",
  "results.startEngineTitle": "Starting {engine} in your browser",
  "results.startEngineLead": "The SQL is ready.",
  "results.engineCouldNotStartTitle": "{engine} could not start",
  "results.engineCouldNotStartBody":
    "The SQL compiled, but the in-page {engine} database is unavailable.",
  "results.runningTitle": "Running in {engine}",
  "results.runningBody": "Executing the generated SQL in the in-page database worker.",
  "results.errorTitle": "{engine} could not run this SQL",
  "results.engineFailedNoMessage": "{engine} failed without an error message",
  "results.viewSql": "View SQL",
  "results.updating": "Updating…",
  "results.running": "Running…",
  "results.noRows": "The query returned no rows.",
  "results.bootCompilerTitle": "Booting the compiler",
  "results.bootCompilerBody":
    "Cagara is loading. {engine} is ready to run the query as soon as compilation finishes.",
  "results.bootBothTitle": "Starting the compiler and {engine}",
  "results.bootBothBody":
    "Two WebAssembly modules are loading in parallel: Cagara to compile the query, and {engine} to execute it. Nothing leaves your browser.",
  "results.bootBothTableBody":
    "Two WebAssembly modules are loading in parallel. The results table will appear as soon as both are ready.",
  "results.compilingBody":
    "{engine} will run the generated SQL as soon as the compiler finishes.",

  "engine.load.duckdbHtml":
    "Loading the in-page DuckDB database and seeding <code>public.users</code> and <code>public.orders</code>.",
  "engine.load.pgliteHtml":
    "Booting PostgreSQL in WebAssembly (PGlite) and seeding <code>public.users</code> and <code>public.orders</code>. The first load fetches about 15 MB of Postgres wasm and data.",

  "data.engineErrorBody":
    "The in-page database is unavailable, so the sample tables cannot be shown.",
  "data.loadingTitle": "Loading the sample tables",
  "data.loadingBody":
    "Querying <code>public.users</code> and <code>public.orders</code> from {engine} in your browser.",
  "data.errorTitle": "Could not load the sample data",
  "data.errorFallback": "the in-page database returned no error message",
  "data.retry": "Try again",
  "data.chip": "In-page {engine}",
  "data.seeded": "· seeded in this tab",
  "data.intro":
    "Cagara declarations describe tables; the in-page database stores the rows. These are the two tables the lessons query, created in your browser when the page loads. Edit a declaration in the editor and the compiler checks against it — the data itself lives here. Switch the engine in the toolbar to run the same queries on DuckDB or PGlite.",
  "data.usersDescription":
    "Ten people. Radia has no orders, which is useful for outer joins.",
  "data.queryFailed": "querying {table} failed",
  "data.ordersDescription":
    "Twenty-four orders across nine users, in paid, pending, refunded and cancelled states.",
} as const;

export type MessageKey = keyof typeof en;
