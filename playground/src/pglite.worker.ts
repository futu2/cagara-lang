// Web Worker that hosts PGlite (PostgreSQL compiled to WebAssembly).
//
// The main thread never imports @electric-sql/pglite: this worker is built
// separately and fetched only when the user selects PGlite. Assets are fetched
// from fixed public URLs and passed explicitly to PGlite, so nothing depends on
// the bundler rewriting PGlite's own `new URL("pglite.wasm", import.meta.url)`
// lookups. The database lives in PGlite's in-memory filesystem and is seeded
// with the same `public.users` / `public.orders` rows as DuckDB.

import { PGlite } from "@electric-sql/pglite";

import { DATASET_STATEMENTS } from "./dataset";
import { pgliteResultToTable } from "./pglite-format";
import type {
  PgliteInitRequest,
  PgliteQueryRequest,
  PgliteWorkerRequest,
  PgliteWorkerResponse,
} from "./types";

interface WorkerScope {
  onmessage: ((event: MessageEvent<PgliteWorkerRequest>) => void) | null;
  postMessage(message: PgliteWorkerResponse): void;
}

const scope = self as unknown as WorkerScope;

let database: PGlite | null = null;

function reportProgress(fraction: number): void {
  scope.postMessage({
    type: "progress",
    loaded: Math.round(fraction * 1000),
    total: 1000,
  });
}

async function fetchBytes(url: string): Promise<Uint8Array> {
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`fetching ${url} failed with HTTP ${response.status}`);
  }
  return new Uint8Array(await response.arrayBuffer());
}

async function initialize(message: PgliteInitRequest): Promise<void> {
  reportProgress(0.03);

  const pgliteWasm = await fetchBytes(message.wasmUrl);
  reportProgress(0.28);
  const initdbWasm = await fetchBytes(message.initdbUrl);
  reportProgress(0.36);
  const data = await fetchBytes(message.dataUrl);
  reportProgress(0.54);

  const pgliteWasmModule = await WebAssembly.compile(pgliteWasm);
  reportProgress(0.66);
  const initdbWasmModule = await WebAssembly.compile(initdbWasm);
  reportProgress(0.74);

  const fsBundle = new Blob([data as unknown as BlobPart]);
  const db = new PGlite({
    pgliteWasmModule,
    initdbWasmModule,
    fsBundle,
    // A fresh in-memory Postgres on every page load: no IndexedDB state to go
    // stale when the tutorial dataset changes.
    dataDir: "memory://",
  });
  reportProgress(0.8);

  await db.waitReady;
  reportProgress(0.9);

  await db.exec(`${DATASET_STATEMENTS.join(";\n")};\n`);
  reportProgress(0.96);

  const versionResult = await db.query<{
    server_version: string;
    full_version: string;
  }>(
    "select current_setting('server_version') as server_version, version() as full_version",
  );
  const row = versionResult.rows[0];
  const serverVersion =
    typeof row?.server_version === "string" ? row.server_version : "unknown";
  const fullVersion = typeof row?.full_version === "string" ? row.full_version : "";
  const version =
    /PGlite\s+([0-9][0-9A-Za-z.+-]*)/.exec(fullVersion)?.[1] ?? "unknown";

  database = db;
  scope.postMessage({ type: "ready", version, serverVersion });
}

async function handleQuery(message: PgliteQueryRequest): Promise<void> {
  const started = performance.now();
  try {
    if (database === null) {
      throw new Error("PGlite is not ready");
    }
    const result = await database.query<Record<string, unknown>>(message.sql);
    scope.postMessage({
      type: "result",
      id: message.id,
      ok: true,
      table: pgliteResultToTable(result.fields, result.rows),
      elapsedMs: performance.now() - started,
      error: null,
    });
  } catch (error) {
    scope.postMessage({
      type: "result",
      id: message.id,
      ok: false,
      table: null,
      elapsedMs: performance.now() - started,
      error: error instanceof Error ? error.message : String(error),
    });
  }
}

scope.onmessage = (event: MessageEvent<PgliteWorkerRequest>) => {
  const message = event.data;
  if (message.type === "init") {
    initialize(message).catch((error: unknown) => {
      const messageText = error instanceof Error ? error.message : String(error);
      scope.postMessage({
        type: "fatal",
        message: `PGlite could not start: ${messageText}`,
      });
    });
    return;
  }
  if (message.type === "query") {
    void handleQuery(message);
  }
};
