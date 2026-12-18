// Main-thread client for the PGlite worker.
//
// PGlite is loaded lazily: this module is imported statically by the app, but
// the heavy Postgres wasm and JS bundle live in `assets/pglite.worker.js`,
// which the browser fetches only when the user selects PGlite. The worker
// answers queries with finished ResultTables, so this client is as thin as the
// DuckDB one.

import type {
  DatabaseClient,
  DatabaseInfo,
  DatabaseProgress,
  PgliteWorkerRequest,
  PgliteWorkerResponse,
  QueryResult,
} from "./types";

export interface PGliteClientOptions {
  workerUrl: string;
  wasmUrl: string;
  initdbUrl: string;
  dataUrl: string;
}

interface Pending {
  resolve: (result: QueryResult) => void;
}

export class PGliteClient implements DatabaseClient {
  private readonly worker: Worker;
  private readonly boot: Promise<DatabaseInfo>;
  private readonly pending = new Map<number, Pending>();
  private queue: Promise<void> = Promise.resolve();
  private nextId = 1;

  constructor(
    options: PGliteClientOptions,
    onProgress?: (progress: DatabaseProgress) => void,
  ) {
    this.worker = new Worker(options.workerUrl, {
      type: "module",
      name: "pglite",
    });

    let resolveReady!: (info: DatabaseInfo) => void;
    let rejectReady!: (error: Error) => void;
    this.boot = new Promise<DatabaseInfo>((resolve, reject) => {
      resolveReady = resolve;
      rejectReady = reject;
    });

    this.worker.onmessage = (event: MessageEvent<PgliteWorkerResponse>) => {
      const message = event.data;
      if (message.type === "progress") {
        onProgress?.({ loaded: message.loaded, total: message.total });
        return;
      }
      if (message.type === "ready") {
        resolveReady({ version: message.version, serverVersion: message.serverVersion });
        return;
      }
      if (message.type === "fatal") {
        const error = new Error(message.message);
        rejectReady(error);
        this.failPending(error);
        return;
      }
      if (message.type === "result") {
        const pending = this.pending.get(message.id);
        if (pending === undefined) {
          return;
        }
        this.pending.delete(message.id);
        pending.resolve({
          ok: message.ok,
          table: message.table,
          elapsedMs: message.elapsedMs,
          error: message.error,
        });
      }
    };

    this.worker.onerror = (event: ErrorEvent) => {
      const error = new Error(event.message || "the PGlite worker crashed");
      rejectReady(error);
      this.failPending(error);
    };

    const init: PgliteWorkerRequest = {
      type: "init",
      wasmUrl: options.wasmUrl,
      initdbUrl: options.initdbUrl,
      dataUrl: options.dataUrl,
    };
    this.worker.postMessage(init);
  }

  ready(): Promise<DatabaseInfo> {
    return this.boot;
  }

  async query(sql: string): Promise<QueryResult> {
    try {
      await this.boot;
    } catch (error) {
      return {
        ok: false,
        table: null,
        elapsedMs: 0,
        error: error instanceof Error ? error.message : String(error),
      };
    }

    return this.enqueue(
      () =>
        new Promise<QueryResult>((resolve) => {
          const id = this.nextId++;
          this.pending.set(id, { resolve });
          const request: PgliteWorkerRequest = { type: "query", id, sql };
          this.worker.postMessage(request);
        }),
    );
  }

  private enqueue<T>(task: () => Promise<T>): Promise<T> {
    const result = this.queue.then(task);
    this.queue = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  private failPending(error: Error): void {
    for (const pending of this.pending.values()) {
      pending.resolve({
        ok: false,
        table: null,
        elapsedMs: 0,
        error: error.message,
      });
    }
    this.pending.clear();
  }

  dispose(): void {
    this.failPending(new Error("PGlite was disposed"));
    this.worker.terminate();
  }
}
