import { expect, test } from "bun:test";

import { formatPgliteCell, pgliteResultToTable } from "../src/pglite-format";

test("PGlite NULL and scalar values", () => {
  expect(formatPgliteCell(null)).toBeNull();
  expect(formatPgliteCell(undefined)).toBeNull();
  expect(formatPgliteCell(42, 23)).toBe("42");
  expect(formatPgliteCell("9.5", 1700)).toBe("9.5");
  expect(formatPgliteCell(9007199254740993n, 20)).toBe("9007199254740993");
  expect(formatPgliteCell(true, 16)).toBe("true");
  expect(formatPgliteCell(false, 16)).toBe("false");
  expect(formatPgliteCell("paid", 1043)).toBe("paid");
});

test("PGlite DATE and TIMESTAMP Date objects become readable strings", () => {
  const date = new Date(Date.UTC(2025, 0, 5));
  expect(formatPgliteCell(date, 1082)).toBe("2025-01-05");
  const timestamp = new Date(Date.UTC(2025, 0, 5, 12, 34, 56));
  expect(formatPgliteCell(timestamp, 1114)).toBe("2025-01-05 12:34:56");
  expect(formatPgliteCell(timestamp, 1184)).toBe("2025-01-05 12:34:56");
});

test("arrays, JSON and unknown OIDs have safe fallbacks", () => {
  expect(formatPgliteCell([1, 2, 3], 1007)).toBe("[1,2,3]");
  expect(formatPgliteCell({ a: 1 }, 114)).toBe('{"a":1}');
  expect(formatPgliteCell({ a: 1n }, 3802)).toBe('{"a":"1"}');
  expect(formatPgliteCell("x", 99999)).toBe("x");
  expect(formatPgliteCell(new Uint8Array([0, 255]), 17)).toBe("\\x00ff");
});

test("pgliteResultToTable maps OIDs to labels, alignment and cells", () => {
  const result = pgliteResultToTable(
    [
      { name: "id", dataTypeID: 23 },
      { name: "name", dataTypeID: 1043 },
      { name: "score", dataTypeID: 1700 },
      { name: "created_at", dataTypeID: 1082 },
    ],
    [
      {
        id: 1,
        name: "Ada",
        score: "9.5",
        created_at: new Date(Date.UTC(2025, 0, 5)),
      },
      { id: 2, name: null, score: null, created_at: null },
    ],
  );

  expect(result.columns).toEqual([
    { name: "id", type: "INT", align: "right" },
    { name: "name", type: "VARCHAR", align: "left" },
    { name: "score", type: "DECIMAL", align: "right" },
    { name: "created_at", type: "DATE", align: "left" },
  ]);
  expect(result.rows).toEqual([
    ["1", "Ada", "9.5", "2025-01-05"],
    ["2", null, null, null],
  ]);
});
