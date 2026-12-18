// Where the `cagara` language server to run comes from.
//
// This deliberately imports no `vscode`, so the search order can be tested
// directly. A lookup that is only ever exercised against a packaged VSIX is
// how the extension came to fail under F5 with `target/release/cagara`
// sitting in the repository root.

import * as fs from "fs";
import * as path from "path";

/** Where a resolved server was found. */
export type ServerSource = "configured" | "bundled-wasm" | "workspace" | "path";

export interface ResolvedServer {
  /**
   * `wasm` is the WebAssembly build bundled with the extension, run through
   * Node's WASI implementation. `executable` is a native binary, either
   * `cagara.path`, a workspace build, or `cagara` on `PATH`.
   */
  kind: "wasm" | "executable";
  /**
   * For `wasm`, the path to `cagara.wasm`; for `executable`, the command to
   * run. A bare command name is resolved through `PATH` when spawned.
   */
  command: string;
  source: ServerSource;
}

export interface ServerSearch {
  /** The `cagara.path` setting, if it is set. */
  configured?: string;
  /** The wasm server bundled in the extension, if this build carries one. */
  bundledWasm?: string;
  /** The `cagara.useLocalBinary` setting: skip the wasm build for a local binary. */
  preferLocal?: boolean;
  /** An untrusted workspace is never searched for a repository-local build. */
  trusted: boolean;
  /** Workspace folder paths, in order. */
  folders: string[];
  /** The executable name for this platform. */
  exe: string;
  /** Injected by tests; defaults to `fs.existsSync`. */
  exists?: (candidate: string) => boolean;
}

/** `dir`, then each ancestor of it, nearest first, ending at the filesystem root. */
export function selfAndAncestors(dir: string): string[] {
  const dirs: string[] = [];
  let current = path.resolve(dir);
  for (;;) {
    dirs.push(current);
    const parent = path.dirname(current);
    if (parent === current) {
      return dirs;
    }
    current = parent;
  }
}

/**
 * Paths that would be accepted as a local server, best first:
 * `target/release` or `target/debug` in a workspace folder or any ancestor of
 * it.
 *
 * The bare executable name is absent on purpose — `PATH` resolves it at
 * spawn, so it is never stat-ed. The bundled wasm is not here either: it is
 * found by [`resolveServer`] before this search unless the user asked for a
 * local binary.
 */
export function serverCandidates(search: ServerSearch): string[] {
  const candidates: string[] = [];
  if (search.trusted) {
    for (const folder of search.folders) {
      for (const dir of selfAndAncestors(folder)) {
        for (const profile of ["release", "debug"]) {
          candidates.push(path.join(dir, "target", profile, search.exe));
        }
      }
    }
  }
  return [...new Set(candidates)];
}

/**
 * The server to run: the configured path, else the bundled wasm, else a
 * `target/` build in the workspace or above it, else the executable name for
 * `PATH` to resolve.
 *
 * `cagara.path` always wins, so pointing at a local binary is one explicit
 * choice. `cagara.useLocalBinary` skips the bundled wasm and searches for a
 * workspace build and then `PATH` without requiring a path to be typed.
 * Searching upward is what makes an extension development host work: F5 opens
 * `examples/`, which has no `target/` of its own, while the build the
 * developer just made sits in the repository root above it.
 */
export function resolveServer(search: ServerSearch): ResolvedServer {
  const configured = search.configured?.trim();
  if (configured) {
    return { kind: "executable", command: configured, source: "configured" };
  }
  const exists = search.exists ?? fs.existsSync;
  if (!search.preferLocal && search.bundledWasm && exists(search.bundledWasm)) {
    return { kind: "wasm", command: search.bundledWasm, source: "bundled-wasm" };
  }
  for (const candidate of serverCandidates(search)) {
    if (exists(candidate)) {
      return {
        kind: "executable",
        command: candidate,
        source: "workspace",
      };
    }
  }
  return { kind: "executable", command: search.exe, source: "path" };
}

/** How a [`ResolvedServer`] reads in a log line, next to its file's date. */
const ORIGIN: Record<ServerSource, string> = {
  configured: "from cagara.path",
  "bundled-wasm": "wasm bundled with the extension",
  workspace: "workspace build",
  path: "from PATH",
};

/** A date as `YYYY-MM-DD HH:MM` in local time, for a log line. */
export function stamp(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}`
  );
}

/**
 * One line naming the server that will run, so "which compiler is this window
 * actually using" is answered from the log instead of from a guess.
 *
 * A bundled server outranks the workspace build and PATH, and an F5 session
 * stages one from the checkout it was launched from — so two checkouts, or a
 * stage older than the sources, silently run a compiler behind the code on
 * screen. The path says which checkout it came from; `fileDate` is the
 * server file's own timestamp, which is the build time for a `target/` build
 * and the *copy* time for a staged one, enough to see that the file is from
 * last week.
 */
export function describeServer(server: ResolvedServer, fileDate?: Date): string {
  const date = fileDate ? `, file dated ${stamp(fileDate)}` : "";
  return `running ${server.command} (${ORIGIN[server.source]}${date})`;
}
