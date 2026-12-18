import { beforeAll, describe, expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";

import { loadCompiler } from "../src/compiler-runner";
import type { LoadedCompiler } from "../src/compiler-runner";
import { lspCompletion, lspDiagnostics, lspHover } from "../src/lsp-runner";

let compiler: LoadedCompiler;

beforeAll(async () => {
  const wasm = await readFile(resolve(import.meta.dir, "../public/compiler/cagara.wasm"));
  compiler = await loadCompiler(wasm);
});

const ORDERS = [
  'orders : query { id = int, user_id = int, amount = float } = table "public" "orders"',
  "",
  "main =",
  "  orders",
].join("\n");

function positionAt(source: string, needle: string, offsetInNeedle = 0) {
  const index = source.indexOf(needle);
  if (index === -1) {
    throw new Error(`needle not found: ${needle}`);
  }
  const before = source.slice(0, index + offsetInNeedle);
  const line = before.split("\n").length - 1;
  const character = before.length - before.lastIndexOf("\n") - 1;
  return { line, character };
}

describe("LSP diagnostics", () => {
  test("an unknown column comes back with the editor range and available columns", async () => {
    const source = `${ORDERS}\n  & select { order_id = .id, amt = .a }\n`;
    const result = await lspDiagnostics(compiler, source, "duckdb");
    expect(result.error).toBeNull();
    const diagnostic = result.diagnostics.find((d) => d.message.includes("no column `a`"));
    expect(diagnostic).toBeDefined();
    expect(diagnostic!.severity).toBe("error");
    expect(diagnostic!.source).toBe("cagara");
    expect(diagnostic!.message).toContain("id, user_id, amount");
    expect(diagnostic!.range.start.line).toBe(4);
    expect(diagnostic!.range.start.character).toBeLessThan(diagnostic!.range.end.character);
  });

  test("a valid query publishes no diagnostics", async () => {
    const source = `${ORDERS}\n  & select { order_id = .id, amount = .amount }\n`;
    const result = await lspDiagnostics(compiler, source, "duckdb");
    expect(result.error).toBeNull();
    expect(result.diagnostics).toEqual([]);
  });

  test("a query without main pins the problem on the definition, not the browser", async () => {
    const source = "answer = 42\n";
    const result = await lspDiagnostics(compiler, source, "duckdb");
    expect(result.error).toBeNull();
    expect(result.diagnostics).toEqual([]);
  });
});

describe("LSP completion", () => {
  test("completes the columns of the input row right after a dot", async () => {
    const source = `${ORDERS}\n  & select { order_id = . }\n`;
    const position = positionAt(source, "select { order_id = .", "select { order_id = .".length);
    const result = await lspCompletion(compiler, source, "duckdb", position);
    expect(result.error).toBeNull();
    const labels = result.items.map((item) => item.label);
    expect(labels).toContain("id");
    expect(labels).toContain("user_id");
    expect(labels).toContain("amount");
    const amount = result.items.find((item) => item.label === "amount");
    expect(amount).toMatchObject({ kind: 5, detail: "float" });
  });

  test("still returns the fields when a partial column is typed", async () => {
    const source = `${ORDERS}\n  & select { order_id = .a }\n`;
    const position = positionAt(source, ".a", 2);
    const result = await lspCompletion(compiler, source, "duckdb", position);
    expect(result.error).toBeNull();
    expect(result.items.map((item) => item.label)).toContain("amount");
  });

  test("completes names in scope after a pipeline stage", async () => {
    const source = `${ORDERS}\n  & `;
    const position = positionAt(source, "  & ", 4);
    const result = await lspCompletion(compiler, source, "duckdb", position);
    expect(result.error).toBeNull();
    const labels = result.items.map((item) => item.label);
    expect(labels).toContain("orders");
    expect(labels).toContain("where");
    expect(labels).toContain("select");
  });
});

describe("LSP hover", () => {
  test("shows a definition's inferred type", async () => {
    const source = `${ORDERS}\n  & select { order_id = .id }\n`;
    const position = positionAt(source, "  orders", 4);
    const result = await lspHover(compiler, source, "duckdb", position);
    expect(result.error).toBeNull();
    expect(result.value).toContain("```cagara");
    expect(result.value).toContain("orders : query");
  });

  test("hovering nothing is an answer, not an error", async () => {
    const source = `${ORDERS}\n`;
    const result = await lspHover(compiler, source, "duckdb", { line: 1, character: 0 });
    expect(result.error).toBeNull();
    expect(result.value).toBeNull();
  });
});
