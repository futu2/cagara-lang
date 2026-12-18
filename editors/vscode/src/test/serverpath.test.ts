// The search order for the language server, including the layout that F5
// creates: the development host opens `examples/`, and the build is in the
// repository root above it.

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  describeServer,
  resolveServer,
  selfAndAncestors,
  stamp,
  type ResolvedServer,
  type ServerSearch,
} from "../serverpath";

/** A real `target/` tree under a throwaway root, so `existsSync` is exercised. */
function tree(files: string[]): { root: string; dispose: () => void } {
  const root = mkdtempSync(join(tmpdir(), "cagara-search-"));
  for (const file of files) {
    mkdirSync(join(root, file, ".."), { recursive: true });
    writeFileSync(join(root, file), "");
  }
  return { root, dispose: () => rmSync(root, { recursive: true, force: true }) };
}

function search(overrides: Partial<ServerSearch> = {}): ServerSearch {
  return { trusted: true, folders: [], exe: "cagara", ...overrides };
}

test("finds the repository build above the opened examples folder", (t) => {
  // `cargo build --release` in the repository root, F5 opening `examples/`.
  const repo = tree(["target/release/cagara", "examples/report.cagara"]);
  t.after(repo.dispose);
  const resolved = resolveServer(search({ folders: [join(repo.root, "examples")] }));
  assert.equal(resolved.kind, "executable");
  assert.equal(resolved.command, join(repo.root, "target/release/cagara"));
  assert.equal(resolved.source, "workspace");
});

test("finds an ancestor build from a deeply nested folder", (t) => {
  const repo = tree(["target/release/cagara", "examples/deep/nest/here"]);
  t.after(repo.dispose);
  const resolved = resolveServer(search({ folders: [join(repo.root, "examples/deep/nest/here")] }));
  assert.equal(resolved.command, join(repo.root, "target/release/cagara"));
});

test("prefers a workspace build over a debug one, and the nearer build", (t) => {
  const repo = tree(["target/release/cagara", "target/debug/cagara", "nested/target/debug/cagara"]);
  t.after(repo.dispose);
  // Nearest directory first, so the nested debug build beats nothing above it.
  const nested = resolveServer(search({ folders: [join(repo.root, "nested")] }));
  assert.equal(nested.command, join(repo.root, "nested/target/debug/cagara"));
  const root = resolveServer(search({ folders: [repo.root] }));
  assert.equal(root.command, join(repo.root, "target/release/cagara"));
});

test("a configured path wins over the bundled wasm and every local candidate", (t) => {
  const repo = tree(["target/release/cagara", "wasm/cagara.wasm"]);
  t.after(repo.dispose);
  const resolved = resolveServer(
    search({
      configured: " /opt/cagara/bin/cagara ",
      bundledWasm: join(repo.root, "wasm/cagara.wasm"),
      folders: [repo.root],
    }),
  );
  assert.deepEqual(resolved, {
    kind: "executable",
    command: "/opt/cagara/bin/cagara",
    source: "configured",
  });
});

test("the bundled wasm wins over a workspace build by default", (t) => {
  const repo = tree(["target/release/cagara", "wasm/cagara.wasm"]);
  t.after(repo.dispose);
  const resolved = resolveServer(
    search({ bundledWasm: join(repo.root, "wasm/cagara.wasm"), folders: [repo.root] }),
  );
  assert.deepEqual(resolved, {
    kind: "wasm",
    command: join(repo.root, "wasm/cagara.wasm"),
    source: "bundled-wasm",
  });
});

test("useLocalBinary skips the bundled wasm and takes the workspace build", (t) => {
  const repo = tree(["target/release/cagara", "wasm/cagara.wasm"]);
  t.after(repo.dispose);
  const resolved = resolveServer(
    search({
      bundledWasm: join(repo.root, "wasm/cagara.wasm"),
      preferLocal: true,
      folders: [repo.root],
    }),
  );
  assert.deepEqual(resolved, {
    kind: "executable",
    command: join(repo.root, "target/release/cagara"),
    source: "workspace",
  });
});

test("useLocalBinary with no workspace build falls back to PATH, not the wasm", () => {
  const resolved = resolveServer(
    search({
      bundledWasm: "/ext/wasm/cagara.wasm",
      preferLocal: true,
      exists: (candidate) => candidate === "/ext/wasm/cagara.wasm",
    }),
  );
  assert.deepEqual(resolved, { kind: "executable", command: "cagara", source: "path" });
});

test("a missing bundled wasm falls through to the local search", (t) => {
  const repo = tree(["target/release/cagara"]);
  t.after(repo.dispose);
  const resolved = resolveServer(
    search({
      bundledWasm: join(repo.root, "wasm/cagara.wasm"),
      folders: [repo.root],
    }),
  );
  assert.deepEqual(resolved, {
    kind: "executable",
    command: join(repo.root, "target/release/cagara"),
    source: "workspace",
  });
});

test("an untrusted workspace is not searched for a build", (t) => {
  const repo = tree(["target/release/cagara"]);
  t.after(repo.dispose);
  // Trust gates only the repository-local probe; `PATH` still resolves.
  const resolved = resolveServer(search({ trusted: false, folders: [repo.root] }));
  assert.deepEqual(resolved, { kind: "executable", command: "cagara", source: "path" });
});

test("falls back to PATH when nothing is found", () => {
  assert.deepEqual(resolveServer(search()), { kind: "executable", command: "cagara", source: "path" });
  assert.deepEqual(resolveServer(search({ folders: ["/nonexistent-workspace"] })), {
    kind: "executable",
    command: "cagara",
    source: "path",
  });
});

test("uses the platform executable name", (t) => {
  const repo = tree(["target/release/cagara.exe"]);
  t.after(repo.dispose);
  const resolved = resolveServer(search({ folders: [repo.root], exe: "cagara.exe" }));
  assert.equal(resolved.command, join(repo.root, "target/release/cagara.exe"));
});

test("selfAndAncestors walks up to the root, nearest first", () => {
  const dirs = selfAndAncestors("/a/b/c");
  assert.deepEqual(dirs.slice(0, 3), ["/a/b/c", "/a/b", "/a"]);
  assert.equal(dirs[dirs.length - 1], "/");
});

test("describeServer names the file, where it came from, and its date", () => {
  // Named directly rather than resolved: the point is the line, not the search.
  const resolved: ResolvedServer = {
    kind: "wasm",
    command: "/ext/wasm/cagara.wasm",
    source: "bundled-wasm",
  };
  const built = new Date(2026, 9, 14, 18, 26);
  assert.equal(
    describeServer(resolved, built),
    "running /ext/wasm/cagara.wasm (wasm bundled with the extension, file dated 2026-10-14 18:26)",
  );
});

test("describeServer says PATH when there is no file to name", () => {
  // A bare name is resolved by `spawn`, so there is nothing to date.
  const resolved = resolveServer(search());
  assert.equal(resolved.source, "path");
  assert.equal(describeServer(resolved), "running cagara (from PATH)");
});

test("stamp pads to a fixed width, so log lines line up", () => {
  assert.equal(stamp(new Date(2026, 0, 5, 4, 7)), "2026-01-05 04:07");
});
