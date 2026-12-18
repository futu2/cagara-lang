import { expect, test } from "bun:test";
import { Type } from "apache-arrow";
import type { DataType } from "apache-arrow";

import { arrowTableToResult, formatCell } from "../src/duckdb";

function typeOf(typeId: Type, extra: Record<string, unknown> = {}): DataType {
  return { typeId, ...extra } as unknown as DataType;
}

test("SQL NULL stays null", () => {
  expect(formatCell(null)).toBeNull();
  expect(formatCell(undefined)).toBeNull();
});

test("bigint and numeric values are stringified without losing digits", () => {
  expect(formatCell(9007199254740993n)).toBe("9007199254740993");
  expect(formatCell(129.9)).toBe("129.9");
  expect(formatCell(0)).toBe("0");
  expect(formatCell(Number.NaN)).toBe("NaN");
  expect(formatCell(true)).toBe("true");
  expect(formatCell(false)).toBe("false");
  expect(formatCell("paid")).toBe("paid");
});

test("Arrow DATE and TIMESTAMP values become readable dates", () => {
  const dateType = typeOf(Type.DateDay);
  expect(formatCell(Date.UTC(2025, 0, 5), dateType)).toBe("2025-01-05");
  expect(formatCell(Date.UTC(2025, 0, 5, 12, 34, 56), typeOf(Type.Timestamp))).toBe("2025-01-05 12:34:56");
});

test("Arrow DECIMAL values honour their scale", () => {
  const decimalType = typeOf(Type.Decimal, { scale: 2, precision: 18 });
  expect(formatCell({ toString: () => "12345" }, decimalType)).toBe("123.45");
  expect(formatCell({ toString: () => "-95" }, typeOf(Type.Decimal, { scale: 1 }))).toBe("-9.5");
  expect(formatCell({ toString: () => "5" }, typeOf(Type.Decimal, { scale: 2 }))).toBe("0.05");
  expect(formatCell({ toString: () => "42" }, typeOf(Type.Decimal, { scale: 0 }))).toBe("42");
});

test("typed arrays and lists have a printable fallback", () => {
  expect(formatCell(new Uint8Array(4))).toBe("[4 bytes]");
  expect(formatCell([1, 2, 3])).toBe("[1,2,3]");
});

test("arrowTableToResult keeps columns and aligns numeric fields right", () => {
  const table = {
    schema: {
      fields: [
        { name: "id", type: typeOf(Type.Int32) },
        { name: "name", type: typeOf(Type.Utf8) },
        { name: "created_at", type: typeOf(Type.DateDay) },
      ],
    },
    toArray: () => [
      {
        toJSON: () => ({
          id: 1,
          name: "Ada",
          created_at: Date.UTC(2025, 0, 5),
        }),
      },
      {
        toJSON: () => ({
          id: 2,
          name: null,
          created_at: null,
        }),
      },
    ],
  };

  const result = arrowTableToResult(table as never);
  expect(result.columns).toEqual([
    { name: "id", type: "INT", align: "right" },
    { name: "name", type: "VARCHAR", align: "left" },
    { name: "created_at", type: "DATE", align: "left" },
  ]);
  expect(result.rows).toEqual([
    ["1", "Ada", "2025-01-05"],
    ["2", null, null],
  ]);
});
