#!/usr/bin/env node
// Stages the WASM build of the language server into wasm/cagara.wasm, where the
// extension looks for the server it runs by default.
//
// The VSIX is universal: one package runs on every platform through the WASI
// runner in `dist/wasi-runner.js`, so there is no per-target binary to stage.
// F5 runs the extension from source rather than from a VSIX, so without this
// it has no bundled server and searches the workspace instead; staging makes
// the development host exercise the same path a released VSIX does.
//
// Run by the "cagara: stage server" preLaunchTask (after `npm run compile`,
// since the extension's `npm run bundle` is what builds the runner) and by
// `npm run stage:server`. It builds the server before copying it: a stage is a
// copy, and a copy is a snapshot, so without the build nothing in the loop
// rebuilds and the editor keeps launching whatever was staged last time.

import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readdirSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const extensionDir = resolve(here, "..");
const repoRoot = resolve(extensionDir, "..", "..");

const RUST_TARGET = "wasm32-wasip1";
const PROFILE = "release";

// `CARGO_TARGET_DIR` is respected so a build in a shared or temporary target
// directory is staged from where Cargo actually wrote it.
const targetRoot = process.env.CARGO_TARGET_DIR
  ? resolve(repoRoot, process.env.CARGO_TARGET_DIR)
  : join(repoRoot, "target");
const source = join(targetRoot, RUST_TARGET, PROFILE, "cagara.wasm");
const destDir = join(extensionDir, "wasm");
const dest = join(destDir, "cagara.wasm");

/**
 * The most recently modified file the server is built from, or undefined.
 * Used only to warn about a build that predates the sources.
 *
 * `tests/` is skipped because a test never reaches the binary: editing one
 * left the guard insisting the build was stale while cargo reported it up to
 * date, so a package that was in fact current could not be produced. An
 * `examples/` or `benches/` directory would be the same. What remains is the
 * source that is compiled into the server, plus the prelude, which is
 * `include_str!`d into it.
 */
function newestSource(root) {
  let newest;
  const consider = (file) => {
    const mtimeMs = statSync(file).mtimeMs;
    if (!newest || mtimeMs > newest.mtimeMs) {
      newest = { path: file, mtimeMs };
    }
  };
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (
        entry.name === "target" ||
        entry.name === "node_modules" ||
        entry.name === "tests" ||
        entry.name.startsWith(".")
      ) {
        continue;
      }
      const candidate = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(candidate);
      } else if (entry.name.endsWith(".rs") || entry.name === "Cargo.toml") {
        consider(candidate);
      }
    }
  };
  const crates = join(root, "crates");
  if (existsSync(crates)) {
    walk(crates);
  }
  for (const file of ["prelude.cagara", "Cargo.toml"]) {
    const candidate = join(root, file);
    if (existsSync(candidate)) {
      consider(candidate);
    }
  }
  return newest;
}

// Build the server first, so the copy below cannot be a snapshot of a build
// from last week. F5 wants what was built; packaging wants a build newer than
// the sources, which the strict check below enforces.
if (process.env.CAGARA_STAGE_NO_BUILD === "1") {
  console.log("cagara: CAGARA_STAGE_NO_BUILD=1, staging the existing wasm build");
} else {
  const build = ["build", "--release", "--locked", "--target", RUST_TARGET, "-p", "cagara-cli"];
  console.log(`cagara: cargo ${build.join(" ")}`);
  const built = spawnSync("cargo", build, { cwd: repoRoot, stdio: "inherit" });
  if (built.error) {
    console.error(`cagara: could not run cargo (${built.error.message}); not staging.`);
    process.exit(1);
  }
  if (built.status !== 0) {
    console.error(
      "cagara: the WebAssembly build failed; not staging an older module.\n" +
        `cagara: the ${RUST_TARGET} target is needed: rustup target add ${RUST_TARGET}`,
    );
    process.exit(built.status ?? 1);
  }
}

// Set by `npm run package`. F5 wants a staged server even from a build that is
// a few seconds behind the sources -- you are iterating. A VSIX is different:
// it is copied around, installed elsewhere, and its bundled server outranks
// every local candidate, so shipping one that predates the sources bakes a
// compiler bug into the extension with nothing on the user's machine able to
// correct it. That is worth refusing rather than warning about.
const strict = process.env.CAGARA_STAGE_STRICT === "1";

if (!existsSync(source)) {
  console.error(
    `cagara: no ${PROFILE} wasm build at ${source}.\n` +
      `Build it first, in ${repoRoot}:\n` +
      `  rustup target add ${RUST_TARGET}\n` +
      `  cargo build --release --target ${RUST_TARGET} -p cagara-cli` +
      (strict
        ? "\nRefusing to package a VSIX with no WebAssembly server in it."
        : "\nThen launch again."),
  );
  process.exit(1);
}

// Checked before staging, so a refusal leaves the previous staging intact
// rather than replacing a good copy with an old one.
const built = statSync(source).mtimeMs;
const newest = newestSource(repoRoot);
const stale = newest && newest.mtimeMs > built;
if (stale && strict) {
  console.error(
    `cagara: the ${PROFILE} wasm build at ${source} is older than ${newest.path}.\n` +
      `Refusing to package a VSIX with a stale compiler: the bundled server\n` +
      `outranks every local candidate, so the extension would run the older\n` +
      `one and no setting on the user's machine could correct it.\n` +
      `Run \`cargo build --release --target ${RUST_TARGET} -p cagara-cli\` and package again.`,
  );
  process.exit(1);
}

mkdirSync(destDir, { recursive: true });
copyFileSync(source, dest);
if (process.platform !== "win32") {
  chmodSync(dest, 0o644);
}
console.log(`cagara: staged ${source} -> ${dest}`);

if (stale) {
  console.warn(
    `cagara: warning: the staged ${PROFILE} wasm build is older than ${newest.path}.\n` +
      `Run \`cargo build --release --target ${RUST_TARGET} -p cagara-cli\` to rebuild, ` +
      `or the extension keeps running the older server.`,
  );
}
