import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { PGlite } from "@electric-sql/pglite";

import { compileScript, loadCompiler } from "../src/compiler-runner";
import type { LoadedCompiler } from "../src/compiler-runner";
import { DATASET_STATEMENTS } from "../src/dataset";
import { LESSONS } from "../src/lessons";
import { cleanSql } from "../src/lib";

// The tutorial's SQL is low-level enough to run on either engine. These tests
// boot a real in-memory PGlite (PostgreSQL) in Bun, seed the same dataset as
// the page, and execute the postgres SQL the wasm compiler emits for every
// lesson. They are the engine-level guarantee behind the PGlite selector.

let compiler: LoadedCompiler;
let database: PGlite;

const EXPECTED_ROWS: Record<string, number> = {
  values: 2,
  columns: 8,
  pipeline: 5,
  aggregate: 7,
  joins: 8,
  nulls: 10,
  windows: 17,
  report: 10,
};

beforeAll(async () => {
  const wasm = await readFile(resolve(import.meta.dir, "../public/compiler/cagara.wasm"));
  compiler = await loadCompiler(wasm);
  database = new PGlite();
  await database.waitReady;
  await database.exec(`${DATASET_STATEMENTS.join(";\n")};\n`);
});

afterAll(async () => {
  await database.close();
});

describe("the shared seed on PGlite", () => {
  test("creates the same tables and row counts as DuckDB", async () => {
    const users = await database.query<{ n: number }>("select count(*)::int as n from public.users");
    const orders = await database.query<{ n: number }>("select count(*)::int as n from public.orders");
    expect(users.rows[0]?.n).toBe(10);
    expect(orders.rows[0]?.n).toBe(24);
  });

  test("Radia has no orders and the paid totals match the tutorial", async () => {
    const radia = await database.query<{ n: number }>(
      "select count(*)::int as n from public.orders where user_id = 10",
    );
    expect(radia.rows[0]?.n).toBe(0);
    const paid = await database.query<{ total: number }>(
      "select sum(amount)::double precision as total from public.orders where status = 'paid'",
    );
    expect(paid.rows[0]?.total).toBeCloseTo(1903.38, 6);
  });
});

describe("every tutorial starter compiles to PostgreSQL and runs on PGlite", () => {
  for (const lesson of LESSONS) {
    test(`lesson ${lesson.id}`, async () => {
      const run = await compileScript(compiler, lesson.code, "postgres");
      expect(run.code, run.stderr).toBe(0);
      expect(run.stderr).toBe("");
      const sql = cleanSql(run.stdout);
      const result = await database.query<Record<string, unknown>>(sql);
      expect(result.rows.length).toBe(EXPECTED_ROWS[lesson.id]!);
    });
  }

  test("the final report has the same leaderboard as DuckDB", async () => {
    const lesson = LESSONS.find((item) => item.id === "report")!;
    const run = await compileScript(compiler, lesson.code, "postgres");
    const result = await database.query<Record<string, unknown>>(cleanSql(run.stdout));
    expect(result.rows[0]).toMatchObject({
      customer: "Katherine Johnson",
      revenue: 328.75,
      position: 1,
    });
    expect(result.rows.at(-1)).toMatchObject({
      customer: "Radia Perlman",
      revenue: 0,
      position: 10,
    });
  });
});
