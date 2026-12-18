#!/usr/bin/env bun
// Copies the two WebAssembly payloads the playground serves into `public/`.
//
//   public/compiler/cagara.wasm        the cagara CLI built for wasm32-wasip1
//   public/duckdb/duckdb-eh.wasm       DuckDB's exception-handling build
//   public/duckdb/duckdb-browser-eh.worker.js  the matching browser worker
//   public/pglite/pglite.wasm, initdb.wasm, pglite.data  PGlite's Postgres
//
// The Cagara module is a Rust build artifact and is not checked in. Prefer the
// newest of the release wasm build and the copy staged for the VS Code
// extension, so a local `cargo build --release --target wasm32-wasip1 -p
// cagara-cli` is picked up automatically and the playground never silently
// runs a stale compiler.

import { copyFile, mkdir, stat } from "node:fs/promises";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const playground = resolve(here, "..");
const repo = resolve(playground, "..");

const publicDir = resolve(playground, "public");

async function copy(from, to) {
  await mkdir(dirname(to), { recursive: true });
  await copyFile(from, to);
}

async function newestExisting(paths) {
  const found = [];
  for (const path of paths) {
    if (existsSync(path)) {
      found.push({ path, mtime: (await stat(path)).mtimeMs });
    }
  }
  found.sort((a, b) => b.mtime - a.mtime);
  return found[0]?.path ?? null;
}

const cagaraWasm = await newestExisting([
  resolve(repo, "target/wasm32-wasip1/release/cagara.wasm"),
  resolve(repo, "editors/vscode/wasm/cagara.wasm"),
]);

if (!cagaraWasm) {
  console.error(
    "cagara-playground: missing compiler wasm.\n" +
      "Build it from the repository root with:\n\n" +
      "  rustup target add wasm32-wasip1\n" +
      "  cargo build --release --locked --target wasm32-wasip1 -p cagara-cli\n",
  );
  process.exit(1);
}

const duckdbDist = resolve(playground, "node_modules/@duckdb/duckdb-wasm/dist");
const duckdbFiles = [
  "duckdb-eh.wasm",
  "duckdb-browser-eh.worker.js",
];
for (const file of duckdbFiles) {
  const source = resolve(duckdbDist, file);
  if (!existsSync(source)) {
    console.error(
      `cagara-playground: missing ${source}.\nRun \`bun install\` in playground/ first.`,
    );
    process.exit(1);
  }
}

const pgliteDist = resolve(playground, "node_modules/@electric-sql/pglite/dist");
const pgliteFiles = ["pglite.wasm", "initdb.wasm", "pglite.data"];
for (const file of pgliteFiles) {
  const source = resolve(pgliteDist, file);
  if (!existsSync(source)) {
    console.error(
      `cagara-playground: missing ${source}.\nRun \`bun install\` in playground/ first.`,
    );
    process.exit(1);
  }
}

await copy(cagaraWasm, resolve(publicDir, "compiler/cagara.wasm"));
for (const file of duckdbFiles) {
  await copy(resolve(duckdbDist, file), resolve(publicDir, "duckdb", file));
}
for (const file of pgliteFiles) {
  await copy(resolve(pgliteDist, file), resolve(publicDir, "pglite", file));
}

const { size } = await stat(resolve(publicDir, "compiler/cagara.wasm"));
console.log(
  `cagara-playground: served compiler ${cagaraWasm} (${(size / 1024 / 1024).toFixed(1)} MiB) + DuckDB and PGlite assets`,
);
