# Cagara Playground

**Live site:** [futu2.github.io/cagara-lang](https://futu2.github.io/cagara-lang/)

An interactive tutorial and playground for [Cagara](../README.md), built as a
pure-frontend single-page app with Bun and TypeScript. There is no backend:
the Cagara compiler, DuckDB and PGlite (PostgreSQL) all run as WebAssembly in
the browser. The build is Bun-only too — `Bun.build` bundles the HTML entry,
the TypeScript and the worker bundles; there is no Vite, webpack or esbuild CLI
involved.

- **Eight guided lessons** take you from literal tables to joins, nullability,
  aggregates, windows and a final report, with the tutorial beside the editor.
- **Live compiler feedback** — every pause in typing runs the real Cagara
  compiler, shows the generated SQL and reports diagnostics with line and
  column.
- **The real language server in the editor** — inline error/warning squiggles
  and lint-gutter markers, column and name completion (after `.`, while typing
  a name, or on Ctrl-Space, or Alt-backtick / Alt-i on macOS), and hover
  tooltips with inferred types and docs. These come from the actual
  `cagara lsp` server, not a browser-side approximation.
- **Two in-page engines** — choose **DuckDB** or **PGlite** (PostgreSQL in
  WebAssembly) in the toolbar. Both run in Web Workers against the same seeded
  tables, `public.users` and `public.orders`. Results are rendered as a data
  grid and the Data tab follows the selected engine. Engines load lazily:
  PGlite's Postgres assets are only fetched when you select it.
- **Target preview and engine routing** — pick any of Cagara's 18 SQL dialects
  to see the SQL it emits. A query executes when the target matches the
  selected engine (`duckdb` for DuckDB, `postgres` for PGlite). Otherwise the
  Results tab shows a preview and a one-click action: switch the target to the
  selected engine, or switch engines to the one that owns the target. Choosing
  an engine in the toolbar also points the target at that engine's dialect.
- **Four languages** — English, 简体中文, 日本語 and Español, selected from the
  header. The first visit follows the browser's `Accept-Language`/`navigator`
  language when it is one of the four; the choice is then saved in
  `localStorage`. Switching language re-renders the UI and all eight lessons
  immediately without reloading, recompiling or resetting edited code.
- **Local-first conveniences** — edits, engine, target, locale and lesson
  progress are saved in `localStorage`, the editor has Cagara syntax
  highlighting and `Ctrl`/`⌘+Enter` runs the query, and the layout works down
  to phone widths.

## Run it

From the repository root, build the compiler module the playground serves:

```sh
rustup target add wasm32-wasip1
cargo build --release --locked --target wasm32-wasip1 -p cagara-cli
```

Then, in this directory:

```sh
cd playground
bun install
bun run dev          # http://localhost:5173
```

The playground targets Bun 1.4.5 (pinned as `packageManager` and in CI), which
provides the HTML entry bundler, `Bun.serve` routes and the `Bun.build` API the
scripts use.

`bun run dev` starts a Bun.serve development server with an HTML import:
Bun bundles `index.html` and the TypeScript/CSS it imports on demand, and the
worker bundles are rebuilt per refresh. `bun run dev` and `bun run build` run
`bun run sync-assets` first. It copies the newest `cagara.wasm` (the release
wasm build, or the copy staged for the VS Code extension), DuckDB's
`duckdb-eh.wasm` plus its browser worker, and PGlite's `pglite.wasm`,
`initdb.wasm` and `pglite.data` into `public/`, which is generated and
git-ignored. If no compiler wasm exists, the script stops and prints the
`cargo build` command above.

For a production build:

```sh
bun run build        # Bun.build -> static site in playground/dist/
bun run preview      # Bun.serve preview at http://localhost:4173
```

`bun run build` (`scripts/build.mjs`) makes three `Bun.build` calls: one bundles
`index.html` (which pulls in `src/main.ts` and `src/styles.css`), and two build
the stable worker bundles `dist/assets/compiler.worker.js` and
`dist/assets/pglite.worker.js` that the app resolves at runtime. The compiler,
DuckDB and PGlite payloads are copied from `public/` into `dist/`. Fonts are
inlined in the built CSS.

`dist/` is fully static and uses relative asset URLs, so it can be served from
a domain root or a sub-path (for example GitHub Pages) with any static file
host. The `.wasm` files should be served with `application/wasm`; the preview
script sets that MIME type automatically.

## Deploying to GitHub Pages

The repository ships [`.github/workflows/pages.yml`](../.github/workflows/pages.yml).
On every push to `master`, and from **Actions → Deploy Playground to GitHub
Pages → Run workflow** for manual runs, it:

1. checks out the commit, builds the `wasm32-wasip1` Cagara compiler with the
   pinned Rust toolchain, and caches Cargo;
2. installs Bun 1.4.5 and runs `bun install --frozen-lockfile` and
   `bun run check` in `playground/` (typecheck, all tests, production build);
3. uploads `playground/dist` as the Pages artifact;
4. deploys that artifact to the `github-pages` environment.

The site is hosted under the repository sub-path, so for this repository the
URL is **<https://futu2.github.io/cagara-lang/>**. No base-path environment
variable is needed: the build already emits relative URLs and resolves the
workers, wasm and Postgres assets against `document.baseURI`.

### One-time setup

1. In GitHub, open **Settings → Pages**.
2. Under **Build and deployment → Source**, choose **GitHub Actions**.
   This step is required once: `GITHUB_TOKEN` cannot enable Pages on its own,
   so the workflow deliberately does not request the `enablement: true`
   behaviour (which would need a personal access token or GitHub App token).
3. Push to `master` or run the workflow manually. The first successful run
   creates the `github-pages` environment and prints the deployed URL in the
   **Deploy** job summary.

If the repository is a fork, the Pages URL follows the fork's owner and name
(`https://<owner>.github.io/<repo>/`); the workflow itself needs no changes.
A custom domain can be added later under **Settings → Pages → Custom domain**.

> GitHub Pages enforces its own repository/Pages settings: the workflow needs
> Pages enabled for the repo and permission to use the `github-pages`
> environment. `GITHUB_TOKEN` is sufficient for the standard setup; no
> repository secret has to be created.

## How it works

```
Cagara source ──▶ compiler.worker.ts ──▶ cagara.wasm (WASI) ──▶ SQL
                                                                  │
                              ┌───────────────────────────────────┴──────────────────────┐
                              ▼                                                          ▼
                    DuckDB-WASM worker (Arrow)                              PGlite worker (PostgreSQL)
                              └───────────────────────────────┬──────────────────────────┘
                                                              ▼
                                                       results table
```

- **Compiler**: `src/compiler.worker.ts` owns an 8 MiB `cagara.wasm`, the same
  `wasm32-wasip1` build the VS Code extension ships. Each compile is one CLI
  invocation, `cagara - --no-config --dialect <target> --pretty`, with the
  editor text on stdin. `@bjorn3/browser_wasi_shim` supplies WASI preview1; the
  runner lives in `src/compiler-runner.ts` and is shared with the tests.
  `--no-config` and stdin mean no filesystem is needed (the prelude is embedded
  in the binary).
- **Language server**: `src/lsp-runner.ts` runs the real `cagara lsp` in the
  same worker. The wasm language server is single-threaded: its sync loop reads
  `Content-Length` frames from stdin and runs until `exit`, so it cannot stay
  resident while the page sends one keystroke at a time. Instead each editor
  feature runs a complete short session — `initialize`, `initialized`,
  `didOpen`, optional `completion`/`hover`, `shutdown`, `exit` — and parses the
  frames it wrote. The diagnostics published after `didOpen` drive the editor's
  inline squiggles and gutter markers; the completion and hover responses drive
  CodeMirror's autocomplete and hover tooltips. One session is about 50 ms of
  wasm work, and the compiled module is reused.
- **DuckDB**: `src/duckdb.ts` boots `@duckdb/duckdb-wasm` in a Web Worker using
  the exception-handling bundle, seeds `public.users` and `public.orders` from
  `src/dataset.ts`, and runs one generated statement at a time through a queue.
  Results cross back as Arrow tables and are converted to display rows (with
  Arrow decimal scales, `DATE`/`TIMESTAMP`, and `BIGINT` handled explicitly).
- **PGlite**: `src/pglite.worker.ts` hosts PGlite 0.5.16 (PostgreSQL 18.6) in
  its own Web Worker; `src/pglite.ts` is its promise client. PGlite is lazy:
  the worker bundle is fetched only when PGlite is selected, then the worker
  fetches the wasm/initdb/data assets explicitly and passes compiled modules
  and an `fsBundle` to `new PGlite(...)`, so nothing relies on the bundler
  rewriting PGlite's `import.meta.url` lookups. The database uses PGlite's
  in-memory filesystem and is seeded with the same portable SQL as DuckDB.
  `src/pglite-format.ts` maps PostgreSQL type OIDs to labels and display cells
  (dates, numeric strings, bigints, arrays, JSON), so both engines produce the
  same `ResultTable`.
- **Engine selection**: `src/main.ts` keeps one lazy runtime per engine (status,
  progress, info, client), picks the engine's dialect (`duckdb` or `postgres`)
  when the engine is chosen, and routes execution only when the target dialect
  matches the selected engine. The selected engine is persisted alongside the
  dialect in `localStorage`; switching engines reloads the Data tab from that
  engine.
- **i18n**: `src/i18n.ts` is a small interpolating catalog layer. UI messages
  live in `src/locales/en.ts`, `zh-CN.ts`, `ja.ts` and `es.ts`; every
  non-English catalog is typed `Record<MessageKey, string>` against the
  English keys, so missing or extra keys are TypeScript errors. Lesson prose
  is in `src/locales/lessons.*.ts` keyed by lesson id, while starter programs
  stay language-independent in `src/lessons.ts`. Static chrome uses
  `data-i18n*` attributes and `applyStaticTranslations()`; dynamic panels,
  diagnostics, counts and plural forms re-render through `t()`/`tCount()`.
  The active locale is applied to `<html lang>`, the document title and meta
  description, and the CodeMirror editor's accessible label.
- **State**: `src/main.ts` is a small vanilla TypeScript app around CodeMirror.
  Lessons and starter programs are in `src/lessons.ts`; pure helpers for
  diagnostics, SQL highlighting and formatting are in `src/lib.ts`. No UI
  framework is needed.
- **Build**: `scripts/build.mjs` uses `Bun.build` three times (HTML entry + two
  workers) and copies the wasm/data payloads; `scripts/dev.mjs` uses `Bun.serve`
  with an HTML import for development; `scripts/preview.mjs` serves `dist/`
  with the right MIME types. The only dev dependencies are TypeScript and
  `@types/bun`.
- **Styles**: `src/styles.css` is the whole design system. Fonts (Inter,
  JetBrains Mono, Instrument Serif) are bundled from Fontsource, Latin subset
  only; the page makes no third-party requests.

### What the playground does not do

- The compiler reads the editor buffer through stdin, not a virtual file
  system, so `import "file.cagara"` and data-file readers such as
  `values (csv "ids.csv")` are unavailable here. Everything else in the
  tutorial is ordinary Cagara.
- Only DuckDB and PGlite execute generated SQL. DuckDB runs target `duckdb`,
  PGlite runs target `postgres`; every other target is a SQL preview, and a
  target owned by the other engine offers to switch engines. Changing the
  target does not change the selected engine on its own.
- The web editor wires diagnostics, completion and hover. The server also
  implements go-to-definition, references, rename, document symbols, formatting,
  semantic tokens, inlay hints, signature help and code actions — they are
  available to the VS Code extension, but these browser entry points are not
  wired into the page yet.
- State is per-tab/per-browser `localStorage`; there is no share-link or file
  upload feature. Both engines use in-memory databases and are re-seeded on
  reload, so each page load starts from the same ten users and 24 orders.
- The playground UI and tutorial are localized, but text produced by Cagara
  itself — compiler diagnostics, LSP hover documentation, completion details
  and generated SQL — remains in English. Dialect names, engine names, table
  data and SQL type labels are also shown as-is.
- The bundled display/mono fonts cover Latin text; Chinese and Japanese
  headings fall back to the system's serif CJK fonts (Songti/SimSun,
  Hiragino Mincho/Yu Mincho, etc.).

## Test and check

```sh
bun run typecheck    # tsc --noEmit
bun run test         # bun test; compiles every lesson with cagara.wasm
bun run check        # typecheck + tests + production build
```

The tests compile all eight starter programs with the real wasm compiler, run
real `cagara lsp` sessions for diagnostics, completion and hover, verify
diagnostic parsing, hover-Markdown rendering and SQL highlighting, check Arrow
formatting for DuckDB (including decimal scale and dates) and OID formatting
for PGlite, boot an in-memory PGlite in Bun to execute the generated
PostgreSQL for every lesson and assert the same row counts and final report as
DuckDB, and check locale detection, interpolation, plural forms and that every
catalog and lesson has non-empty prose in all four languages. They need
`public/compiler/cagara.wasm`, which `bun run test` prepares by running
`sync-assets`.

The same `bun run check` is the build gate in the GitHub Pages workflow, so a
deployment only publishes a site whose typecheck, tests and Bun build pass.

### Browser support

DuckDB's single-threaded exception-handling build is used, so the page does not
need `SharedArrayBuffer`, COOP/COEP headers, or cross-origin isolation. Current
Chrome, Edge, Firefox and Safari support WebAssembly exception handling; on a
browser without it the compiler still runs, and the Results/Data tabs show a
clear message that DuckDB could not start. PGlite needs only ordinary
WebAssembly and runs single-threaded in its own worker. If PGlite's assets
cannot be fetched, selecting it shows an error in the Engine pill and a message
in the Results/Data tabs while DuckDB remains available.

## Project layout

```
playground/
  index.html              page shell (Bun HTML entry)
  src/
    favicon.svg           hashed into dist by Bun's HTML bundler
    main.ts               app shell, state, rendering, actions
    editor.ts             CodeMirror 6 setup + Cagara stream highlighter
    compiler.worker.ts    Web Worker that boots and caches cagara.wasm
    compiler-runner.ts    WASI runner shared by the worker and tests
    lsp-runner.ts         short `cagara lsp` sessions: diagnostics, completion, hover
    compiler.ts           promise client for the worker
    duckdb.ts             DuckDB-WASM boot, seeding, Arrow conversion
    pglite.worker.ts      Web Worker that boots PGlite and runs SQL
    pglite.ts             lazy PGlite client (assets + worker protocol)
    pglite-format.ts      PostgreSQL OID labels and display-cell formatting
    dataset.ts            sample tables and SQL seed statements
    lessons.ts            eight tutorial lessons and starter programs
    i18n.ts               locale detection, t()/tCount(), lesson localization
    lib.ts                diagnostics, SQL highlighter, small formatters
    locales/
      en.ts, zh-CN.ts, ja.ts, es.ts        UI catalogs
      lessons.zh-CN.ts, lessons.ja.ts, lessons.es.ts  lesson prose
    styles.css            layout and visual design
    types.ts              shared types
  scripts/
    sync-assets.mjs       copies compiler + DuckDB + PGlite payloads into public/
    build.mjs             Bun.build -> dist/ (HTML entry + workers + payloads)
    dev.mjs               Bun.serve development server
    preview.mjs           Bun.serve static preview of dist/
  tests/                  bun:test suites
```

## Adding a lesson or changing the tutorial

Add the id to `LessonId` and an entry to `LESSONS` in `src/lessons.ts` with a
stable `id`, English `navTitle`, `kicker`, `title`, HTML `body`, `tryIt` and a
starter `code` containing `main = …`. Then add the translated prose for that
id to `src/locales/lessons.zh-CN.ts`, `lessons.ja.ts` and `lessons.es.ts`;
TypeScript reports any missing lesson id. The progress rail, previous/next
buttons, local persistence and completion count pick it up automatically. Run
`bun run test` afterwards: the test that compiles every starter will tell you
if a language change has invalidated the tutorial, and the i18n test checks
that every lesson has prose in every locale.

## Adding a language

1. Copy `src/locales/en.ts` to `src/locales/<tag>.ts`, typed as
   `Record<MessageKey, string>`, and translate every value. Keys ending in
   `Html` intentionally contain the small `<code>`/`<strong>` snippets the UI
   inserts from the static catalog.
2. Copy `src/locales/lessons.es.ts` to `src/locales/lessons.<tag>.ts` and
   translate each lesson's `navTitle`, `kicker`, `title`, HTML `body` and
   `tryIt`.
3. Register the locale in `LOCALES`, `LOCALE_LABELS`, `catalogs`,
   `lessonCatalogs` in `src/i18n.ts`, and add a language-prefix rule in
   `detectLocale` if it is not covered.
4. Run `bun run typecheck` and `bun run test`. The catalog types catch missing
   or extra UI keys, and the lesson catalog type catches missing lessons.

## License

MIT, matching the rest of the repository.
