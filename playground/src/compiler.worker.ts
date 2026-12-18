// Web Worker that owns the Cagara WebAssembly module.
//
// The module is fetched and compiled once; each edit or editor feature is a
// cheap new WASI instantiation. The heavy work stays off the main thread so
// typing stays responsive.
//
// Three request types arrive here:
//   analyze    CLI compile for SQL + an LSP session for inline diagnostics
//   completion LSP completion at a document position
//   hover      LSP hover at a document position

import { compileScript, loadCompiler } from "./compiler-runner";
import type { LoadedCompiler } from "./compiler-runner";
import { lspCompletion, lspDiagnostics, lspHover } from "./lsp-runner";
import type { AnalyzeResponse, WorkerRequest, WorkerResponse } from "./types";

interface WorkerScope {
  onmessage: ((event: MessageEvent<WorkerRequest>) => void) | null;
  postMessage(message: WorkerResponse): void;
}

const scope = self as unknown as WorkerScope;

let boot: Promise<LoadedCompiler> | null = null;

async function fetchCompiler(wasmUrl: string): Promise<LoadedCompiler> {
  const response = await fetch(wasmUrl);
  if (!response.ok) {
    throw new Error(`fetching the compiler failed with HTTP ${response.status} (${wasmUrl})`);
  }
  return loadCompiler(await response.arrayBuffer());
}

async function handleAnalyze(message: Extract<WorkerRequest, { type: "analyze" }>): Promise<void> {
  let response: AnalyzeResponse;
  try {
    const compiler = await boot;
    if (compiler === null) {
      throw new Error("the compiler has not been initialised");
    }
    const started = performance.now();
    const run = await compileScript(compiler, message.source, message.dialect);
    const compileMs = performance.now() - started;
    const lsp = await lspDiagnostics(compiler, message.source, message.dialect);
    response = {
      type: "analyzed",
      id: message.id,
      ok: run.code === 0,
      exitCode: run.code,
      stdout: run.stdout,
      stderr: run.stderr,
      durationMs: compileMs,
      diagnostics: lsp.diagnostics,
      lspError: lsp.error,
    };
  } catch (error) {
    response = {
      type: "analyzed",
      id: message.id,
      ok: false,
      exitCode: 1,
      stdout: "",
      stderr: `playground: ${error instanceof Error ? error.message : String(error)}`,
      durationMs: 0,
      diagnostics: [],
      lspError: null,
    };
  }
  scope.postMessage(response);
}

scope.onmessage = (event: MessageEvent<WorkerRequest>) => {
  const message = event.data;
  if (message.type === "init") {
    boot = fetchCompiler(message.wasmUrl);
    boot
      .then(({ version }) => {
        scope.postMessage({ type: "ready", version });
      })
      .catch((error: unknown) => {
        const messageText = error instanceof Error ? error.message : String(error);
        scope.postMessage({
          type: "fatal",
          message: `The compiler could not start: ${messageText}`,
        });
      });
    return;
  }

  if (message.type === "analyze") {
    void handleAnalyze(message);
    return;
  }

  if (message.type === "completion" || message.type === "hover") {
    void (async () => {
      try {
        const compiler = await boot;
        if (compiler === null) {
          throw new Error("the compiler has not been initialised");
        }
        if (message.type === "completion") {
          const result = await lspCompletion(compiler, message.source, message.dialect, message.position);
          scope.postMessage({
            type: "completion",
            id: message.id,
            items: result.items,
            error: result.error,
          });
        } else {
          const result = await lspHover(compiler, message.source, message.dialect, message.position);
          scope.postMessage({
            type: "hover",
            id: message.id,
            value: result.value,
            error: result.error,
          });
        }
      } catch (error) {
        const messageText = `playground: ${error instanceof Error ? error.message : String(error)}`;
        if (message.type === "completion") {
          scope.postMessage({ type: "completion", id: message.id, items: [], error: messageText });
        } else {
          scope.postMessage({ type: "hover", id: message.id, value: null, error: messageText });
        }
      }
    })();
  }
};
