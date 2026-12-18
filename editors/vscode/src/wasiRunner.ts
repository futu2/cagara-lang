// Runs the bundled `cagara.wasm` through Node's WASI implementation.
//
// The extension spawns this file with the editor's own Node runtime
// (`process.execPath` plus `ELECTRON_RUN_AS_NODE`), so the wasm server needs
// nothing installed on the user's machine and the same VSIX runs on every
// platform. The guest's stdio is this process's stdio, which is how the
// language server speaks LSP over stdin/stdout.
//
// `dist/wasi-runner.js` is built from this file by `scripts/bundle.mjs`; it is
// not part of `dist/extension.js` because WebAssembly.compile and WASI belong
// in the child process, not the extension host.

import { existsSync, readFileSync } from "node:fs";
import { WASI } from "node:wasi";

import { wasiEnv, wasiPreopens } from "./wasi";

// Node provides `WebAssembly`, but the extension's TypeScript lib is ES2022
// without DOM, so name the two functions used here instead of widening every
// file's globals.
declare const WebAssembly: {
  compile(bytes: Uint8Array): Promise<object>;
  instantiate(module: object, imports: object): Promise<object>;
};

async function main(): Promise<void> {
  const [wasmPath, ...args] = process.argv.slice(2);
  if (!wasmPath) {
    process.stderr.write("cagara: wasi runner: missing path to cagara.wasm\n");
    process.exitCode = 2;
    return;
  }
  const wasi = new WASI({
    version: "preview1",
    args: ["cagara", ...args],
    env: wasiEnv(process.env, process.platform, process.cwd()),
    preopens: wasiPreopens(process.platform, existsSync),
    returnOnExit: true,
  });
  const module = await WebAssembly.compile(readFileSync(wasmPath));
  const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
  process.exitCode = wasi.start(instance) ?? 0;
}

void main().catch((err: unknown) => {
  const message = err instanceof Error ? err.message : String(err);
  process.stderr.write(`cagara: wasi runner: ${message}\n`);
  process.exitCode = 1;
});
