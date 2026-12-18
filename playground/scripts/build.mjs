#!/usr/bin/env bun
// Builds the playground as a static site with Bun's own bundler.
//
//   index.html -> dist/index.html, hashed JS/CSS/favicon assets
//   src/compiler.worker.ts -> dist/assets/compiler.worker.js
//   src/pglite.worker.ts -> dist/assets/pglite.worker.js (loaded lazily)
//   public/compiler, public/duckdb, public/pglite -> copied to dist/
//
// No Vite, esbuild CLI or other tool is involved: `Bun.build` bundles the HTML
// entry (which pulls in main.ts and styles.css), and separate `Bun.build` calls
// produce the worker bundles the app starts at runtime.

import { copyFile, mkdir, rm } from "node:fs/promises";
import { existsSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const dist = resolve(root, "dist");
const publicDir = resolve(root, "public");

function fail(logs) {
  for (const log of logs) {
    console.error(log);
  }
  process.exit(1);
}

const APP_ASSETS = [
  "compiler/cagara.wasm",
  "duckdb/duckdb-eh.wasm",
  "duckdb/duckdb-browser-eh.worker.js",
  "pglite/pglite.wasm",
  "pglite/initdb.wasm",
  "pglite/pglite.data",
];

const WORKERS = [
  { entry: "src/compiler.worker.ts", name: "compiler.worker.js" },
  { entry: "src/pglite.worker.ts", name: "pglite.worker.js" },
];

async function main() {
  for (const asset of APP_ASSETS) {
    if (!existsSync(resolve(publicDir, asset))) {
      console.error(
        `cagara-playground: missing public/${asset}. Run \`bun run sync-assets\` first.`,
      );
      process.exit(1);
    }
  }

  await rm(dist, { recursive: true, force: true });

  const app = await Bun.build({
    entrypoints: [resolve(root, "index.html")],
    outdir: dist,
    target: "browser",
    minify: true,
    sourcemap: "none",
  });
  if (!app.success) {
    fail(app.logs);
  }

  const workerOutputs = [];
  for (const worker of WORKERS) {
    const built = await Bun.build({
      entrypoints: [resolve(root, worker.entry)],
      outdir: resolve(dist, "assets"),
      target: "browser",
      minify: true,
      sourcemap: "none",
      splitting: false,
      // Stable names: the app resolves `assets/<worker>.js` against the page
      // URL, so the worker paths must not depend on the hash of this build.
      naming: {
        entry: worker.name,
        chunk: `${worker.name.replace(/\.js$/, "")}.[hash].js`,
        asset: `${worker.name.replace(/\.js$/, "")}.[hash].[ext]`,
      },
    });
    if (!built.success) {
      fail(built.logs);
    }
    workerOutputs.push(...built.outputs);
  }

  for (const asset of APP_ASSETS) {
    const to = resolve(dist, asset);
    await mkdir(dirname(to), { recursive: true });
    await copyFile(resolve(publicDir, asset), to);
  }

  const outputs = [...app.outputs, ...workerOutputs]
    .filter((output) => output.path !== undefined)
    .map((output) => relative(dist, output.path))
    .sort();
  console.log(`cagara-playground: built ${outputs.length + APP_ASSETS.length} files into ${dist}`);
  for (const output of outputs) {
    console.log(`  ${output}`);
  }
}

await main();
