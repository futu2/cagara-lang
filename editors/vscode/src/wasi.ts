// The WASI details of running the bundled `cagara.wasm`, kept free of
// `node:wasi` so the path mapping can be tested in plain node.
//
// The guest is a Unix-like WASI program even when the host is Windows: its
// filesystem is the preopened tree, and its working directory starts at `/`.
// Both are translated here rather than in the Rust build, which should see one
// filesystem model wherever it runs.

/**
 * The preopened directories a WASI guest sees.
 *
 * On Unix the host root is enough: a `file://` path from the editor (`/tmp/q`)
 * is a guest path too. On Windows a guest path from the editor looks like
 * `/c:/Users/me/q` — `url` sees the wasm target as Unix — so each existing
 * drive is preopened at `/c:` (and `/C:`, since VS Code's URI casing varies).
 * Mapping a drive root onto a guest path keeps the guest's absolute path equal
 * to the host's file path after that translation.
 */
export function wasiPreopens(
  platform: string,
  exists: (candidate: string) => boolean,
): Record<string, string> {
  if (platform !== "win32") {
    return { "/": "/" };
  }
  const preopens: Record<string, string> = {};
  for (let code = "A".charCodeAt(0); code <= "Z".charCodeAt(0); code++) {
    const letter = String.fromCharCode(code);
    const root = `${letter}:\\`;
    if (exists(root)) {
      preopens[`/${letter.toLowerCase()}:`] = root;
      preopens[`/${letter}:`] = root;
    }
  }
  return preopens;
}

/**
 * A host working directory as a guest path that one of [`wasiPreopens`]'
 * entries covers.
 *
 * WASI preview1 has no way to set the initial working directory, and Node's
 * WASI always starts the guest at `/`. The Rust side reads `CAGARA_WASM_CWD`
 * and changes to it before parsing arguments, so relative paths and the search
 * for `cagara.toml` start where the native binary would have started.
 */
export function guestCwd(platform: string, hostCwd: string): string {
  const unix = hostCwd.replace(/\\/g, "/");
  if (platform !== "win32") {
    return unix;
  }
  const drive = /^([A-Za-z]):\/?(.*)$/.exec(unix);
  if (!drive) {
    return unix.startsWith("/") ? unix : `/${unix}`;
  }
  const rest = drive[2] ? `/${drive[2]}` : "";
  return `/${drive[1].toLowerCase()}:${rest}`;
}

/**
 * The environment handed to the guest: the runner's own, with the working
 * directory added under the name the Rust entry point reads.
 */
export function wasiEnv(
  base: NodeJS.ProcessEnv,
  platform: string,
  hostCwd: string,
): Record<string, string> {
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(base)) {
    if (typeof value === "string") {
      env[key] = value;
    }
  }
  env.CAGARA_WASM_CWD = guestCwd(platform, hostCwd);
  return env;
}
