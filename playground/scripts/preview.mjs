#!/usr/bin/env bun
// Serves the static `dist/` produced by `bun run build`.
// Includes the MIME types the static payloads need, notably application/wasm.

import { existsSync } from "node:fs";
import { extname, resolve, sep } from "node:path";

const root = resolve(import.meta.dir, "..");
const dist = resolve(root, "dist");
const port = Number(process.env.PORT ?? 4173);

if (!existsSync(resolve(dist, "index.html"))) {
  console.error("cagara-playground: dist/index.html is missing. Run `bun run build` first.");
  process.exit(1);
}

const CONTENT_TYPES = {
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".ico": "image/x-icon",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".map": "application/json; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".wasm": "application/wasm",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
};

function serve() {
  const basePort = Number(process.env.PORT ?? 4173);
  for (let candidate = basePort; candidate < basePort + 20; candidate++) {
    try {
      return Bun.serve({
        port: candidate,
        hostname: "127.0.0.1",
        async fetch(request) {
          const url = new URL(request.url);
          let pathname;
          try {
            pathname = decodeURIComponent(url.pathname);
          } catch {
            return new Response("Bad request", { status: 400 });
          }
          if (pathname === "/") {
            pathname = "/index.html";
          }

          const filePath = resolve(dist, `.${pathname}`);
          if (filePath !== dist && !filePath.startsWith(dist + sep)) {
            return new Response("Forbidden", { status: 403 });
          }

          const file = Bun.file(filePath);
          if (!(await file.exists())) {
            return new Response("Not found", { status: 404 });
          }

          return new Response(file, {
            headers: {
              "content-type": CONTENT_TYPES[extname(filePath).toLowerCase()] ?? "application/octet-stream",
              "cache-control": "no-cache",
            },
          });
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
console.log(`cagara-playground: previewing dist/ at http://127.0.0.1:${server.port}/`);
