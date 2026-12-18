// Turning PGlite's Postgres result rows into the same ResultTable the UI draws
// for DuckDB.
//
// PGlite returns `fields` with Postgres type OIDs but only a `dataTypeID`, not
// a type name, and rows as plain objects. Dates arrive as JS Date objects,
// numeric (OID 1700) as strings, int8 as numbers or bigints, and booleans as
// JS booleans. This module is pure so the tests can cover it without booting
// Postgres.

import type { ResultColumn, ResultTable } from "./types";

interface PgTypeInfo {
  label: string;
  align: "left" | "right";
  date?: boolean;
  timestamp?: boolean;
}

const TYPES: Record<number, PgTypeInfo> = {
  16: { label: "BOOLEAN", align: "left" },
  17: { label: "BYTEA", align: "left" },
  18: { label: "CHAR", align: "left" },
  19: { label: "NAME", align: "left" },
  20: { label: "BIGINT", align: "right" },
  21: { label: "SMALLINT", align: "right" },
  23: { label: "INT", align: "right" },
  25: { label: "TEXT", align: "left" },
  26: { label: "OID", align: "right" },
  114: { label: "JSON", align: "left" },
  700: { label: "REAL", align: "right" },
  701: { label: "DOUBLE", align: "right" },
  790: { label: "MONEY", align: "right" },
  1042: { label: "CHAR", align: "left" },
  1043: { label: "VARCHAR", align: "left" },
  1082: { label: "DATE", align: "left", date: true },
  1083: { label: "TIME", align: "left" },
  1114: { label: "TIMESTAMP", align: "left", timestamp: true },
  1184: { label: "TIMESTAMPTZ", align: "left", timestamp: true },
  1186: { label: "INTERVAL", align: "left" },
  1266: { label: "TIMETZ", align: "left" },
  1700: { label: "DECIMAL", align: "right" },
  2950: { label: "UUID", align: "left" },
  3802: { label: "JSONB", align: "left" },
  // Common array OIDs. The UI keeps arrays left-aligned like other text values.
  1000: { label: "BOOLEAN[]", align: "left" },
  1005: { label: "SMALLINT[]", align: "left" },
  1007: { label: "INT[]", align: "left" },
  1009: { label: "TEXT[]", align: "left" },
  1015: { label: "VARCHAR[]", align: "left" },
  1016: { label: "BIGINT[]", align: "left" },
  1021: { label: "REAL[]", align: "left" },
  1022: { label: "DOUBLE[]", align: "left" },
  1115: { label: "TIMESTAMP[]", align: "left" },
  1182: { label: "DATE[]", align: "left" },
  1185: { label: "TIMESTAMPTZ[]", align: "left" },
  1231: { label: "DECIMAL[]", align: "left" },
  199: { label: "JSON[]", align: "left" },
  3807: { label: "JSONB[]", align: "left" },
};

const UNKNOWN: PgTypeInfo = { label: "UNKNOWN", align: "left" };

function infoForOid(oid: number | undefined): PgTypeInfo {
  if (oid === undefined) {
    return UNKNOWN;
  }
  return TYPES[oid] ?? { label: `OID ${oid}`, align: "left" };
}

function jsonSafe(_key: string, value: unknown): unknown {
  return typeof value === "bigint" ? value.toString() : value;
}

/** Convert one PGlite value to display text, keeping SQL NULL as `null`. */
export function formatPgliteCell(value: unknown, oid?: number): string | null {
  if (value === null || value === undefined) {
    return null;
  }
  const info = infoForOid(oid);
  if (value instanceof Date) {
    const iso = value.toISOString();
    if (info.date) {
      return iso.slice(0, 10);
    }
    if (info.timestamp) {
      return iso.replace("T", " ").slice(0, 19);
    }
    return iso;
  }
  if (typeof value === "bigint") {
    return value.toString();
  }
  if (typeof value === "number") {
    return String(value);
  }
  if (typeof value === "boolean") {
    return value ? "true" : "false";
  }
  if (typeof value === "string") {
    if (info.date && /^\d{4}-\d\d-\d\dT/.test(value)) {
      return value.slice(0, 10);
    }
    if (info.timestamp && /^\d{4}-\d\d-\d\dT/.test(value)) {
      return value.replace("T", " ").replace(/\.\d+/, "").slice(0, 19);
    }
    return value;
  }
  if (value instanceof Uint8Array) {
    return `\\x${[...value.slice(0, 24)].map((byte) => byte.toString(16).padStart(2, "0")).join("")}${value.length > 24 ? "…" : ""}`;
  }
  if (Array.isArray(value)) {
    return JSON.stringify(value, jsonSafe);
  }
  if (typeof value === "object") {
    try {
      return JSON.stringify(value, jsonSafe);
    } catch {
      return String(value);
    }
  }
  return String(value);
}

export function pgliteResultToTable(
  fields: { name: string; dataTypeID: number }[],
  rows: Record<string, unknown>[],
): ResultTable {
  const columns: ResultColumn[] = fields.map((field) => {
    const info = infoForOid(field.dataTypeID);
    return { name: field.name, type: info.label, align: info.align };
  });
  const tableRows: (string | null)[][] = rows.map((row) =>
    fields.map((field) => formatPgliteCell(row[field.name], field.dataTypeID)),
  );
  return { columns, rows: tableRows };
}
