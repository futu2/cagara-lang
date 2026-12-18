// Runs the Cagara compiler module through a WASI shim.
//
// This file is shared by the browser worker (`compiler.worker.ts`) and the
// tests, so the arguments the playground compiles with are defined once. It
// expects the `cagara` CLI built for wasm32-wasip1. Each compile is one CLI
// invocation:
//
//   cagara - --no-config --dialect duckdb --pretty
//
// The source arrives on stdin as `<stdin>`; stdout is the SQL and stderr is the
// diagnostics. WASI preview1 needs no filesystem here: the prelude is embedded
// in the binary and `--no-config` avoids looking for `cagara.toml`.

import { WASI, ConsoleStdout, OpenFile, File } from "@bjorn3/browser_wasi_shim";

export interface CagaraRun {
  code: number;
  stdout: string;
  stderr: string;
}

export interface LoadedCompiler {
  module: WebAssembly.Module;
  /** The version from `cagara --version`, e.g. "0.8.5". */
  version: string;
}

function concatChunks(chunks: Uint8Array[]): Uint8Array {
  let length = 0;
  for (const chunk of chunks) {
    length += chunk.length;
  }
  const joined = new Uint8Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    joined.set(chunk, offset);
    offset += chunk.length;
  }
  return joined;
}

function decode(bytes: Uint8Array): string {
  return new TextDecoder("utf-8").decode(bytes);
}

export interface RawCagaraRun {
  code: number;
  stdout: Uint8Array;
  stderr: Uint8Array;
}

/**
 * Run one CLI invocation and keep stdout/stderr as bytes.
 *
 * The LSP transport is `Content-Length`-framed, and those lengths are UTF-8
 * bytes, so the LSP runner must not slice a decoded string. Everything else
 * can use [`runCagara`], which wraps this.
 */
export async function runCagaraRaw(
  module: WebAssembly.Module,
  args: string[],
  stdin: Uint8Array,
): Promise<RawCagaraRun> {
  const stdout: Uint8Array[] = [];
  const stderr: Uint8Array[] = [];
  const fds = [
    // fd 0: the source (or the LSP frames) the program reads from stdin.
    new OpenFile(new File(stdin)),
    // fd 1: SQL or LSP frames.
    new ConsoleStdout((data) => {
      stdout.push(data.slice());
    }),
    // fd 2: diagnostics and logs.
    new ConsoleStdout((data) => {
      stderr.push(data.slice());
    }),
  ];

  // `debug: false` matters: browser_wasi_shim treats an omitted option as
  // "enable debug logging", which would spam the console with WASI calls.
  const wasi = new WASI(["cagara", ...args], [], fds, { debug: false });
  const instance = await WebAssembly.instantiate(module, {
    wasi_snapshot_preview1: wasi.wasiImport,
  });

  // browser_wasi_shim types the instance structurally; WebAssembly.Instance's
  // generic `exports` record is the same object at runtime.
  const wasiInstance = instance as unknown as {
    exports: { memory: WebAssembly.Memory; _start: () => unknown };
  };

  let code = 0;
  let runtimeError = "";
  try {
    code = wasi.start(wasiInstance);
  } catch (error) {
    code = 1;
    runtimeError = `\n playground: compiler wasm failed: ${error instanceof Error ? error.message : String(error)}`;
  }

  let stderrBytes = concatChunks(stderr);
  if (runtimeError.length > 0) {
    const extra = new TextEncoder().encode(runtimeError);
    const withError = new Uint8Array(stderrBytes.length + extra.length);
    withError.set(stderrBytes, 0);
    withError.set(extra, stderrBytes.length);
    stderrBytes = withError;
  }

  return {
    code,
    stdout: concatChunks(stdout),
    stderr: stderrBytes,
  };
}

export async function runCagara(
  module: WebAssembly.Module,
  args: string[],
  stdin: string,
): Promise<CagaraRun> {
  const raw = await runCagaraRaw(module, args, new TextEncoder().encode(stdin));
  return {
    code: raw.code,
    stdout: decode(raw.stdout),
    stderr: decode(raw.stderr),
  };
}

export async function loadCompiler(bytes: BufferSource): Promise<LoadedCompiler> {
  const module = await WebAssembly.compile(bytes);
  const versionRun = await runCagara(module, ["--version"], "");
  const version = versionRun.stdout.trim().replace(/^cagara\s+/, "") || "unknown";
  return { module, version };
}

/** Compile one source string for a target dialect, with pretty SQL. */
export function compileScript(
  compiler: LoadedCompiler,
  source: string,
  dialect: string,
): Promise<CagaraRun> {
  return runCagara(
    compiler.module,
    ["-", "--no-config", "--dialect", dialect, "--pretty"],
    source,
  );
}
