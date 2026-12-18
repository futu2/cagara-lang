#!/usr/bin/env node
// `npm run package` -- stage the WebAssembly compiler, then hand off to
// `vsce package` for the universal VSIX.
//
// One package runs everywhere: the extension carries `wasm/cagara.wasm` and
// runs it through the WASI runner with the editor's own Node, so there is no
// per-platform VSIX and no `--target` to select. The native binaries in the
// GitHub release remain the command-line download; the extension does not
// bundle them.
//
// Staging is still done here rather than in a `prepackage` script so that
// packaging cannot silently use a stale module. `CAGARA_STAGE_STRICT=1` makes
// the stage script refuse a wasm build older than its sources: a bundled
// server outranks `cagara.path`, a workspace build and PATH, so shipping an
// old one would make every user run that compiler with no way to correct it
// from their machine.

import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const extensionDir = resolve(here, "..");

const args = process.argv.slice(2);
if (args.some((a) => a === "--target" || a.startsWith("--target="))) {
  console.error(
    "cagara: the VSIX is universal now; `--target` is gone.\n" +
      "Pass `-o <file>` if you want a particular VSIX filename.",
  );
  process.exit(1);
}

console.log("cagara: packaging the universal WebAssembly VSIX; staging the compiler first");

// Compile before staging. The stage script only needs Cargo, but the VSIX must
// carry the matching `dist/wasi-runner.js`, and compiling here also keeps the
// old ordering bug impossible: `vsce` runs `vscode:prepublish` -> `tsc` only
// after packing starts.
const compiled = spawnSync("npm", ["run", "compile"], {
  cwd: extensionDir,
  stdio: "inherit",
  shell: process.platform === "win32",
});
if (compiled.status !== 0) {
  console.error("cagara: not packaging; the extension did not compile");
  process.exit(compiled.status ?? 1);
}

const staged = spawnSync(process.execPath, [join(here, "stage-server.mjs")], {
  cwd: extensionDir,
  stdio: "inherit",
  env: {
    ...process.env,
    // Refuse to ship a compiler that predates its sources. The stage script
    // only warns by default, because F5 wants to run whatever was built last.
    CAGARA_STAGE_STRICT: "1",
  },
});
if (staged.status !== 0) {
  console.error("cagara: not packaging; the WebAssembly compiler could not be staged");
  process.exit(staged.status ?? 1);
}

const vsce = join(extensionDir, "node_modules", ".bin", "vsce");
const packed = spawnSync(vsce, ["package", "--skip-license", ...args], {
  cwd: extensionDir,
  stdio: "inherit",
});
process.exit(packed.status ?? 1);
