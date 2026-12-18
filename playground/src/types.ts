export const DIALECTS = [
  "duckdb",
  "ansi",
  "postgres",
  "sqlite",
  "mysql",
  "tsql",
  "bigquery",
  "snowflake",
  "trino",
  "presto",
  "athena",
  "spark",
  "databricks",
  "starrocks",
  "redshift",
  "oracle",
  "hive",
  "clickhouse",
] as const;

export type Dialect = (typeof DIALECTS)[number];

export const ENGINES = ["duckdb", "pglite"] as const;
export type Engine = (typeof ENGINES)[number];

export type PaneTab = "sql" | "results" | "data";

export interface Diagnostic {
  severity: "error" | "warning";
  line: number | null;
  column: number | null;
  message: string;
  /** The whole diagnostic block, including the source excerpt and carets. */
  raw: string;
}

export interface CompileOutcome {
  /** True when the compiler exited 0. A file without `main` also exits 0. */
  ok: boolean;
  exitCode: number;
  stdout: string;
  stderr: string;
  durationMs: number;
}

export interface CompilerInfo {
  /** The version printed by `cagara --version`, e.g. "0.8.5". */
  version: string;
}

export interface LspPosition {
  /** Zero-based line, as LSP defines it. */
  line: number;
  /** Zero-based UTF-16 code units, as LSP defines it. */
  character: number;
}

export interface LspRange {
  start: LspPosition;
  end: LspPosition;
}

export interface LspDiagnostic {
  range: LspRange;
  severity: "error" | "warning" | "info";
  code: string | null;
  source: string;
  message: string;
}

export interface LspCompletionItem {
  label: string;
  /** LSP CompletionItemKind; 3 is Function, 5 Field, 6 Variable, and so on. */
  kind: number | null;
  detail: string | null;
  sortText: string | null;
}

/** What `cagara lsp` publishes for the open buffer. */
export interface LspDiagnosticsResult {
  diagnostics: LspDiagnostic[];
  error: string | null;
}

export interface LspCompletionResult {
  items: LspCompletionItem[];
  error: string | null;
}

export interface LspHoverResult {
  value: string | null;
  error: string | null;
}

export interface AnalyzeOutcome extends CompileOutcome {
  diagnostics: LspDiagnostic[];
  /** Set when the LSP session itself failed; `diagnostics` is then empty. */
  lspError: string | null;
}

export interface AnalyzeRequest {
  type: "analyze";
  id: number;
  source: string;
  dialect: Dialect;
}

export interface AnalyzeResponse {
  type: "analyzed";
  id: number;
  ok: boolean;
  exitCode: number;
  stdout: string;
  stderr: string;
  durationMs: number;
  diagnostics: LspDiagnostic[];
  lspError: string | null;
}

export interface CompletionRequest {
  type: "completion";
  id: number;
  source: string;
  dialect: Dialect;
  position: LspPosition;
}

export interface CompletionResponse {
  type: "completion";
  id: number;
  items: LspCompletionItem[];
  error: string | null;
}

export interface HoverRequest {
  type: "hover";
  id: number;
  source: string;
  dialect: Dialect;
  position: LspPosition;
}

export interface HoverResponse {
  type: "hover";
  id: number;
  value: string | null;
  error: string | null;
}

export interface InitRequest {
  type: "init";
  wasmUrl: string;
}

export interface ReadyResponse {
  type: "ready";
  version: string;
}

export interface FatalResponse {
  type: "fatal";
  message: string;
}

export type WorkerRequest = InitRequest | AnalyzeRequest | CompletionRequest | HoverRequest;
export type WorkerResponse =
  | ReadyResponse
  | FatalResponse
  | AnalyzeResponse
  | CompletionResponse
  | HoverResponse;

export interface ResultColumn {
  name: string;
  /** A short SQL-ish type name, derived from the Arrow field type. */
  type: string;
  align: "left" | "right";
}

export interface ResultTable {
  columns: ResultColumn[];
  /** Cells are already display-ready; `null` is SQL NULL, not the string "null". */
  rows: (string | null)[][];
}

export interface QueryResult {
  ok: boolean;
  table: ResultTable | null;
  elapsedMs: number;
  error: string | null;
}

export interface DatabaseInfo {
  /** Engine/package version: "v1.4.3" for DuckDB, "0.5.16" for PGlite. */
  version: string;
  /** For PGlite, the PostgreSQL server version, e.g. "18.6". */
  serverVersion?: string;
}

export interface DatabaseProgress {
  loaded: number;
  total: number;
}

/** Common surface of the two in-page database clients. */
export interface DatabaseClient {
  ready(): Promise<DatabaseInfo>;
  query(sql: string): Promise<QueryResult>;
}

// Messages between the main thread and pglite.worker.ts. PGlite runs in its
// own worker so booting Postgres and executing SQL never block the editor.
export interface PgliteInitRequest {
  type: "init";
  wasmUrl: string;
  initdbUrl: string;
  dataUrl: string;
}

export interface PgliteQueryRequest {
  type: "query";
  id: number;
  sql: string;
}

export type PgliteWorkerRequest = PgliteInitRequest | PgliteQueryRequest;

export interface PgliteProgressResponse {
  type: "progress";
  loaded: number;
  total: number;
}

export interface PgliteReadyResponse {
  type: "ready";
  version: string;
  serverVersion: string;
}

export interface PgliteFatalResponse {
  type: "fatal";
  message: string;
}

export interface PgliteResultResponse {
  type: "result";
  id: number;
  ok: boolean;
  table: ResultTable | null;
  elapsedMs: number;
  error: string | null;
}

export type PgliteWorkerResponse =
  | PgliteProgressResponse
  | PgliteReadyResponse
  | PgliteFatalResponse
  | PgliteResultResponse;

export type BootStatus =
  | { state: "loading"; detail?: string }
  | { state: "ready"; detail: string }
  | { state: "error"; detail: string };
