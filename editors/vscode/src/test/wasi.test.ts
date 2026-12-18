// The WASI path mapping: the guest sees a Unix filesystem even on Windows,
// and its working directory has to be reachable through one of the preopens.

import assert from "node:assert/strict";
import { test } from "node:test";

import { guestCwd, wasiEnv, wasiPreopens } from "../wasi";

test("on Unix the host root is the guest's preopen, and paths pass through", () => {
  assert.deepEqual(wasiPreopens("linux", () => false), { "/": "/" });
  assert.deepEqual(wasiPreopens("darwin", () => false), { "/": "/" });
  assert.equal(guestCwd("linux", "/home/me/project"), "/home/me/project");
});

test("on Windows every existing drive is preopened under both casings", () => {
  const preopens = wasiPreopens("win32", (candidate) => candidate === "C:\\" || candidate === "D:\\");
  assert.deepEqual(preopens, {
    "/c:": "C:\\",
    "/C:": "C:\\",
    "/d:": "D:\\",
    "/D:": "D:\\",
  });
});

test("a Windows working directory becomes a guest path under its drive preopen", () => {
  assert.equal(guestCwd("win32", "C:\\Users\\me\\project"), "/c:/Users/me/project");
  assert.equal(guestCwd("win32", "d:\\work"), "/d:/work");
  assert.equal(guestCwd("win32", "C:\\"), "/c:");
});

test("the runner's environment reaches the guest with the working directory added", () => {
  const env = wasiEnv(
    { PATH: "/usr/bin", DROP_ME: undefined as unknown as string, EXISTING: "old" },
    "linux",
    "/home/me/project",
  );
  assert.deepEqual(env, {
    PATH: "/usr/bin",
    EXISTING: "old",
    CAGARA_WASM_CWD: "/home/me/project",
  });
});
