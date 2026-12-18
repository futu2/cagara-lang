import { beforeAll, describe, expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";

import { compileScript, loadCompiler } from "../src/compiler-runner";
import type { LoadedCompiler } from "../src/compiler-runner";
import { DATASET_STATEMENTS, DATASET_TABLES } from "../src/dataset";
import { LESSONS, lessonById } from "../src/lessons";
import { cleanSql, parseDiagnostics } from "../src/lib";

let compiler: LoadedCompiler;

beforeAll(async () => {
  const wasm = await readFile(resolve(import.meta.dir, "../public/compiler/cagara.wasm"));
  compiler = await loadCompiler(wasm);
});

describe("tutorial outline", () => {
  test("has eight unique lessons with a main definition in each starter", () => {
    expect(LESSONS).toHaveLength(8);
    expect(new Set(LESSONS.map((lesson) => lesson.id)).size).toBe(LESSONS.length);
    for (const lesson of LESSONS) {
      expect(lesson.code).toContain("main =");
      expect(lesson.code.trim().length).toBeGreaterThan(40);
      expect(lessonById(lesson.id)).toBe(lesson);
    }
  });

  test("the first lesson starts with the literal-table introduction", () => {
    expect(LESSONS[0]!.code).toContain("values [");
    expect(LESSONS[0]!.code).toContain("main =");
  });

  test("the dataset declares both tables and seeds them in separate statements", () => {
    expect(DATASET_TABLES.map((table) => table.qualified)).toEqual(["public.users", "public.orders"]);
    expect(DATASET_STATEMENTS.length).toBeGreaterThanOrEqual(5);
    expect(DATASET_STATEMENTS.join("\n")).toContain("CREATE TABLE public.users");
    expect(DATASET_STATEMENTS.join("\n")).toContain("CREATE TABLE public.orders");
    expect(DATASET_STATEMENTS.join("\n")).toContain("INSERT INTO public.orders");
  });
});

describe("the compiler accepts every tutorial starter", () => {
  test("reports a version", () => {
    expect(compiler.version).toMatch(/^\d+\.\d+\.\d+/);
  });

  for (const lesson of LESSONS) {
    test(`lesson ${lesson.id} compiles to a DuckDB query`, async () => {
      const run = await compileScript(compiler, lesson.code, "duckdb");
      expect(run.code, run.stderr).toBe(0);
      expect(run.stderr).toBe("");
      expect(cleanSql(run.stdout)).toMatch(/^(SELECT|WITH|VALUES)\b/);
    });
  }
});

describe("diagnostics reach the playground in the shape the UI parses", () => {
  test("a missing column is reported with its line and available columns", async () => {
    const source = [
      'users : query { id = int, name = string } = table "public" "users"',
      "",
      "main =",
      "  users",
      "  & where (.age > 18)",
      "",
    ].join("\n");
    const run = await compileScript(compiler, source, "duckdb");
    expect(run.code).toBe(1);
    expect(run.stdout).toBe("");
    const diagnostics = parseDiagnostics(run.stderr);
    expect(diagnostics).toHaveLength(1);
    expect(diagnostics[0]).toMatchObject({ severity: "error", line: 5 });
    expect(diagnostics[0]!.message).toContain("no column `age`");
    expect(diagnostics[0]!.message).toContain("id, name");
  });

  test("a file without main compiles quietly, as a library", async () => {
    const run = await compileScript(compiler, "answer = 42\n", "duckdb");
    expect(run.code).toBe(0);
    expect(cleanSql(run.stdout)).toBe("");
    expect(run.stderr).toBe("");
  });

  test("a different target changes the emitted SQL", async () => {
    const source = [
      'events : query { created_at = date } = table "public" "events"',
      "",
      "main = events & select { weekday = dayOfWeek .created_at }",
      "",
    ].join("\n");
    const duck = await compileScript(compiler, source, "duckdb");
    const mysql = await compileScript(compiler, source, "mysql");
    expect(duck.code).toBe(0);
    expect(mysql.code).toBe(0);
    expect(cleanSql(duck.stdout)).not.toBe(cleanSql(mysql.stdout));
  });
});
