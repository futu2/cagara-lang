// DuckDB-WASM, running entirely in the page.
//
// The tutorial's `table "public" "orders"` declarations compile to ordinary SQL
// against `public.orders`. This module boots DuckDB in its own worker, seeds
// `public.users` and `public.orders`, and runs the SQL the Cagara compiler
// produced. Nothing leaves the browser.

import * as duckdb from "@duckdb/duckdb-wasm";
import { Type } from "apache-arrow";
import type { DataType, Table } from "apache-arrow";
import { DATASET_STATEMENTS } from "./dataset";
import type {
  DatabaseClient,
  DatabaseInfo,
  DatabaseProgress,
  QueryResult,
  ResultColumn,
  ResultTable,
} from "./types";

const NUMERIC_TYPES = new Set<number>([
  Type.Int,
  Type.Int8,
  Type.Int16,
  Type.Int32,
  Type.Int64,
  Type.Uint8,
  Type.Uint16,
  Type.Uint32,
  Type.Uint64,
  Type.Float,
  Type.Float32,
  Type.Float64,
  Type.Decimal,
]);

const DATE_TYPES = new Set<number>([Type.Date, Type.DateDay, Type.DateMillisecond]);

const TIMESTAMP_TYPES = new Set<number>([
  Type.Timestamp,
  Type.TimestampSecond,
  Type.TimestampMillisecond,
  Type.TimestampMicrosecond,
  Type.TimestampNanosecond,
]);

function typeLabel(type: DataType): string {
  switch (type.typeId) {
    case Type.Int8:
    case Type.Int16:
    case Type.Int32:
    case Type.Int:
      return "INT";
    case Type.Int64:
      return "BIGINT";
    case Type.Uint8:
    case Type.Uint16:
    case Type.Uint32:
    case Type.Uint64:
      return "UINT";
    case Type.Float:
    case Type.Float32:
    case Type.Float64:
      return "DOUBLE";
    case Type.Decimal:
      return "DECIMAL";
    case Type.Bool:
      return "BOOLEAN";
    case Type.Utf8:
      return "VARCHAR";
    case Type.Date:
    case Type.DateDay:
    case Type.DateMillisecond:
      return "DATE";
    case Type.Timestamp:
    case Type.TimestampSecond:
    case Type.TimestampMillisecond:
    case Type.TimestampMicrosecond:
    case Type.TimestampNanosecond:
      return "TIMESTAMP";
    case Type.Null:
      return "NULL";
    default:
      return type.toString();
  }
}

function alignFor(type: DataType): "left" | "right" {
  return NUMERIC_TYPES.has(type.typeId) ? "right" : "left";
}

/**
 * Arrow hands DECIMAL values back as a fixed-width integer (a Uint32Array
 * subclass whose `toString()` is the unscaled integer) with the scale on the
 * field type. Without applying that scale, 9.5 from `VALUES (9.5)` would be
 * shown as "95" — or, because it is a typed array, as "[16 bytes]".
 */
function formatDecimal(raw: string, scale: number): string {
  let digits = raw;
  let negative = false;
  if (digits.startsWith("-")) {
    negative = true;
    digits = digits.slice(1);
  }
  if (scale > 0) {
    digits = digits.padStart(scale + 1, "0");
    digits = `${digits.slice(0, -scale)}.${digits.slice(-scale)}`;
  }
  return negative ? `-${digits}` : digits;
}

/** Format one Arrow value as display text, keeping SQL NULL as `null`. */
export function formatCell(value: unknown, type?: DataType): string | null {
  if (value === null || value === undefined) {
    return null;
  }
  if (value instanceof Date) {
    return TIMESTAMP_TYPES.has(type?.typeId ?? -1)
      ? value.toISOString().replace("T", " ").slice(0, 19)
      : value.toISOString().slice(0, 10);
  }
  if (type !== undefined && type.typeId === Type.Decimal) {
    const scale = (type as unknown as { scale: number }).scale;
    return formatDecimal(String(value), scale);
  }
  if (typeof value === "bigint") {
    return value.toString();
  }
  if (typeof value === "number") {
    if (type !== undefined && DATE_TYPES.has(type.typeId)) {
      return new Date(value).toISOString().slice(0, 10);
    }
    if (type !== undefined && TIMESTAMP_TYPES.has(type.typeId)) {
      return new Date(value).toISOString().replace("T", " ").slice(0, 19);
    }
    return Number.isFinite(value) ? String(value) : String(value);
  }
  if (typeof value === "boolean") {
    return value ? "true" : "false";
  }
  if (typeof value === "string") {
    return value;
  }
  if (ArrayBuffer.isView(value)) {
    return `[${value.byteLength} bytes]`;
  }
  if (Array.isArray(value)) {
    return JSON.stringify(value, (_key, inner: unknown) =>
      typeof inner === "bigint" ? inner.toString() : inner,
    );
  }
  if (typeof value === "object") {
    try {
      return JSON.stringify(value, (_key, inner: unknown) =>
        typeof inner === "bigint" ? inner.toString() : inner,
      );
    } catch {
      return String(value);
    }
  }
  return String(value);
}

/** Convert an Arrow table into the plain rows the UI renders. */
export function arrowTableToResult(table: Table): ResultTable {
  const fields = table.schema.fields;
  const columns: ResultColumn[] = fields.map((field) => ({
    name: field.name,
    type: typeLabel(field.type),
    align: alignFor(field.type),
  }));

  const rows: (string | null)[][] = [];
  for (const row of table.toArray() as Iterable<unknown>) {
    const record =
      typeof (row as { toJSON?: () => unknown }).toJSON === "function"
        ? ((row as { toJSON: () => unknown }).toJSON() as Record<string, unknown>)
        : (row as Record<string, unknown>);
    rows.push(fields.map((field) => formatCell(record[field.name], field.type)));
  }
  return { columns, rows };
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  return String(error);
}

/**
 * A small queued wrapper around one DuckDB connection.
 *
 * DuckDB answers one query at a time per connection. The queue makes a fast
 * auto-run and a Data-tab preview serialize instead of racing, and it lets a
 * stale run finish harmlessly while the UI ignores its answer.
 */
export class DuckDbClient implements DatabaseClient {
  private db: duckdb.AsyncDuckDB | null = null;
  private conn: duckdb.AsyncDuckDBConnection | null = null;
  private boot: Promise<DatabaseInfo> | null = null;
  private queue: Promise<void> = Promise.resolve();
  private readonly onProgress: ((progress: DatabaseProgress) => void) | undefined;

  constructor(onProgress?: (progress: DatabaseProgress) => void) {
    this.onProgress = onProgress;
  }

  ready(): Promise<DatabaseInfo> {
    if (this.boot === null) {
      this.boot = this.start();
    }
    return this.boot;
  }

  private async start(): Promise<DatabaseInfo> {
    const features = await duckdb.getPlatformFeatures();
    if (!features.wasmExceptions) {
      throw new Error(
        "This browser does not support WebAssembly exception handling, which DuckDB's in-page build needs. Try a current Chrome, Edge, Firefox or Safari.",
      );
    }

    const moduleUrl = new URL("duckdb/duckdb-eh.wasm", document.baseURI).href;
    const workerUrl = new URL("duckdb/duckdb-browser-eh.worker.js", document.baseURI).href;

    const worker = new Worker(workerUrl, { name: "duckdb" });
    const logger = new duckdb.ConsoleLogger(duckdb.LogLevel.WARNING);
    const db = new duckdb.AsyncDuckDB(logger, worker);

    await db.instantiate(moduleUrl, null, (progress) => {
      this.onProgress?.({
        loaded: progress.bytesLoaded,
        total: progress.bytesTotal,
      });
    });

    try {
      const conn = await db.connect();
      for (const statement of DATASET_STATEMENTS) {
        await conn.query(statement);
      }
      this.db = db;
      this.conn = conn;
      const version = await db.getVersion();
      return { version };
    } catch (error) {
      await db.terminate().catch(() => undefined);
      throw error;
    }
  }

  private enqueue<T>(task: () => Promise<T>): Promise<T> {
    const result = this.queue.then(task);
    this.queue = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  async query(sql: string): Promise<QueryResult> {
    try {
      await this.ready();
    } catch (error) {
      return { ok: false, table: null, elapsedMs: 0, error: errorMessage(error) };
    }

    return this.enqueue(async () => {
      const started = performance.now();
      try {
        if (this.conn === null) {
          throw new Error("DuckDB is not connected");
        }
        const table = await this.conn.query(sql);
        return {
          ok: true,
          table: arrowTableToResult(table),
          elapsedMs: performance.now() - started,
          error: null,
        };
      } catch (error) {
        return {
          ok: false,
          table: null,
          elapsedMs: performance.now() - started,
          error: errorMessage(error),
        };
      }
    });
  }

  async dispose(): Promise<void> {
    if (this.conn !== null) {
      await this.conn.close().catch(() => undefined);
    }
    if (this.db !== null) {
      await this.db.terminate().catch(() => undefined);
    }
  }
}
