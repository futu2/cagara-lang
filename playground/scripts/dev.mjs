#!/usr/bin/env bun
// Development server, built on Bun.serve with an HTML import.
//
// Bun bundles index.html (and the TypeScript/CSS it imports) on demand and
// serves it through its development server. The compiler and PGlite workers
// are separate bundles, so `/assets/*.worker.js` rebuilds them per request to
// pick up worker changes on refresh. The wasm/data payloads and the DuckDB
// worker are served straight from public/.

import { existsSync } from "node:fs";
import { resolve } from "node:path";
import homepage from "../index.html";

const root = resolve(import.meta.dir, "..");
const publicDir = resolve(root, "public");
const port = Number(process.env.PORT ?? 5173);

const RUNTIME_ASSETS = [
  "compiler/cagara.wasm",
  "duckdb/duckdb-eh.wasm",
  "duckdb/duckdb-browser-eh.worker.js",
  "pglite/pglite.wasm",
  "pglite/initdb.wasm",
  "pglite/pglite.data",
];

const WORKER_ROUTES = {
  "/assets/compiler.worker.js": "src/compiler.worker.ts",
  "/assets/pglite.worker.js": "src/pglite.worker.ts",
};

for (const asset of RUNTIME_ASSETS) {
  if (!existsSync(resolve(publicDir, asset))) {
    console.error(
      `cagara-playground: missing public/${asset}.\n` +
        "Run `bun run sync-assets` (the predev hook normally does this).",
    );
    process.exit(1);
  }
}

async function workerResponse(entry) {
  const built = await Bun.build({
    entrypoints: [resolve(root, entry)],
    target: "browser",
    sourcemap: "inline",
    splitting: false,
  });
  if (!built.success) {
    for (const log of built.logs) {
      console.error(log);
    }
    return new Response("console.error('cagara: worker build failed');", {
      status: 500,
      headers: {
        "content-type": "text/javascript; charset=utf-8",
        "cache-control": "no-store",
      },
    });
  }
  return new Response(await built.outputs[0].text(), {
    headers: {
      "content-type": "text/javascript; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function serve() {
  const basePort = Number(process.env.PORT ?? 5173);
  for (let candidate = basePort; candidate < basePort + 20; candidate++) {
    try {
      return Bun.serve({
        port: candidate,
        hostname: "127.0.0.1",
        development: true,
        routes: Object.fromEntries([
          ["/", homepage],
          ...Object.entries(WORKER_ROUTES).map(([path, entry]) => [
            path,
            () => workerResponse(entry),
          ]),
        ]),
        fetch(request) {
          let pathname;
          try {
            pathname = decodeURIComponent(new URL(request.url).pathname).replace(/^\/+/, "");
          } catch {
            return new Response("Bad request", { status: 400 });
          }
          if (RUNTIME_ASSETS.includes(pathname)) {
            return new Response(Bun.file(resolve(publicDir, pathname)));
          }
          return new Response("Not found", { status: 404 });
        },
      });
    } catch (error) {
      const inUse =
        (error && typeof error === "object" && error.code === "EADDRINUSE") ||
        (error instanceof Error && /in use/i.test(error.message));
      if (!inUse) {
        throw error;
      }
      console.warn(`cagara-playground: port ${candidate} is in use, trying ${candidate + 1}`);
    }
  }
  throw new Error(`cagara-playground: no free port in ${basePort}..${basePort + 19}`);
}

const server = serve();
console.log(`cagara-playground: dev server at http://127.0.0.1:${server.port}/`);
console.log("  edit src/ — Bun rebuilds the HTML entry and the workers; refresh to see changes");
