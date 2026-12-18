// Cagara's real language server, run as short WASI sessions.
//
// `cagara lsp` is a stdio language server. The wasm build is single-threaded
// (WASI preview1 has no threads), so its `run_sync` loop reads frames from
// stdin and runs until exit. In a browser page it therefore cannot stay
// resident while the UI feeds it one keystroke at a time. Instead each editor
// feature runs a complete, tiny session over stdin:
//
//   initialize -> initialized -> didOpen -> [completion | hover] -> shutdown -> exit
//
// The server publishes diagnostics for the open buffer after `didOpen`, so the
// same session that answers a completion or hover request also says what is
// wrong with the document. One session costs about 50 ms of wasm work, and the
// module itself is compiled once and reused.
//
// Using the real server (rather than a browser-side approximation) is what
// keeps editor diagnostics, field completion, name completion and hover types
// identical to VS Code's.

import { runCagaraRaw } from "./compiler-runner";
import type { LoadedCompiler } from "./compiler-runner";
import type {
  Dialect,
  LspCompletionItem,
  LspCompletionResult,
  LspDiagnostic,
  LspDiagnosticsResult,
  LspHoverResult,
  LspPosition,
} from "./types";

const DOCUMENT_URI = "file:///query.cagara";
const INITIALIZE_ID = 1;
const REQUEST_ID = 2;
const SHUTDOWN_ID = 3;

interface RpcError {
  code: number;
  message: string;
}

interface RpcMessage {
  jsonrpc?: string;
  id?: number | string | null;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: RpcError;
}

type ExtraMethod = "textDocument/completion" | "textDocument/hover";

interface ExtraRequest {
  method: ExtraMethod;
  position: LspPosition;
}

function frame(message: unknown): string {
  const body = JSON.stringify(message);
  // Content-Length counts UTF-8 bytes, not JS string length.
  const length = new TextEncoder().encode(body).length;
  return `Content-Length: ${length}\r\n\r\n${body}`;
}

function headerEnd(bytes: Uint8Array, from: number): number {
  for (let i = from; i + 3 < bytes.length; i++) {
    if (
      bytes[i] === 13 &&
      bytes[i + 1] === 10 &&
      bytes[i + 2] === 13 &&
      bytes[i + 3] === 10
    ) {
      return i;
    }
  }
  return -1;
}

function parseFrames(bytes: Uint8Array): RpcMessage[] {
  const decoder = new TextDecoder();
  const messages: RpcMessage[] = [];
  let position = 0;
  while (position < bytes.length) {
    const end = headerEnd(bytes, position);
    if (end === -1) {
      break;
    }
    const header = decoder.decode(bytes.subarray(position, end));
    const match = /content-length:\s*(\d+)/i.exec(header);
    if (match === null) {
      break;
    }
    const length = Number(match[1]);
    const start = end + 4;
    if (start + length > bytes.length) {
      break;
    }
    const body = decoder.decode(bytes.subarray(start, start + length));
    try {
      messages.push(JSON.parse(body) as RpcMessage);
    } catch {
      // A malformed frame is skipped; the rest of the session still parses.
    }
    position = start + length;
  }
  return messages;
}

interface SessionResult {
  messages: RpcMessage[];
}

async function runLspSession(
  compiler: LoadedCompiler,
  source: string,
  dialect: Dialect,
  extra: ExtraRequest | null,
): Promise<SessionResult> {
  const messages: unknown[] = [
    {
      jsonrpc: "2.0",
      id: INITIALIZE_ID,
      method: "initialize",
      params: {
        processId: null,
        rootUri: null,
        capabilities: {},
        initializationOptions: { dialect },
      },
    },
    { jsonrpc: "2.0", method: "initialized", params: {} },
    {
      jsonrpc: "2.0",
      method: "textDocument/didOpen",
      params: {
        textDocument: {
          uri: DOCUMENT_URI,
          languageId: "cagara",
          version: 1,
          text: source,
        },
      },
    },
  ];

  if (extra !== null) {
    messages.push({
      jsonrpc: "2.0",
      id: REQUEST_ID,
      method: extra.method,
      params: {
        textDocument: { uri: DOCUMENT_URI },
        position: extra.position,
      },
    });
  }

  messages.push({ jsonrpc: "2.0", id: SHUTDOWN_ID, method: "shutdown", params: null });
  messages.push({ jsonrpc: "2.0", method: "exit", params: null });

  const input = new TextEncoder().encode(messages.map(frame).join(""));
  const run = await runCagaraRaw(compiler.module, ["lsp"], input);
  const stderr = new TextDecoder("utf-8").decode(run.stderr).trim();
  if (run.code !== 0) {
    throw new Error(stderr || `cagara lsp exited with code ${run.code}`);
  }
  return { messages: parseFrames(run.stdout) };
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function readPosition(value: unknown): LspPosition | null {
  if (!isObject(value)) {
    return null;
  }
  const line = value.line;
  const character = value.character;
  if (typeof line !== "number" || typeof character !== "number") {
    return null;
  }
  return { line, character };
}

function readDiagnostic(raw: unknown): LspDiagnostic | null {
  if (!isObject(raw) || !isObject(raw.range)) {
    return null;
  }
  const start = readPosition(raw.range.start);
  const end = readPosition(raw.range.end);
  if (start === null || end === null || typeof raw.message !== "string") {
    return null;
  }
  const severity = raw.severity === 1 ? "error" : raw.severity === 2 ? "warning" : "info";
  const code =
    typeof raw.code === "string" || typeof raw.code === "number" ? String(raw.code) : null;
  return {
    range: { start, end },
    severity,
    code,
    source: typeof raw.source === "string" ? raw.source : "cagara",
    message: raw.message,
  };
}

/** Diagnostics from the last publish for the open document. */
function publishedDiagnostics(messages: RpcMessage[]): LspDiagnostic[] {
  let latest: LspDiagnostic[] = [];
  for (const message of messages) {
    if (message.method !== "textDocument/publishDiagnostics" || !isObject(message.params)) {
      continue;
    }
    if (message.params.uri !== DOCUMENT_URI || !Array.isArray(message.params.diagnostics)) {
      continue;
    }
    latest = message.params.diagnostics
      .map(readDiagnostic)
      .filter((diagnostic): diagnostic is LspDiagnostic => diagnostic !== null);
  }
  return latest;
}

function responseFor(messages: RpcMessage[], id: number): RpcMessage | null {
  return messages.find((message) => message.id === id) ?? null;
}

function responseError(response: RpcMessage): string | null {
  if (isObject(response.error) && typeof response.error.message === "string") {
    return response.error.message;
  }
  return null;
}

function readCompletionItems(result: unknown): LspCompletionItem[] {
  const rawItems = Array.isArray(result)
    ? result
    : isObject(result) && Array.isArray(result.items)
      ? result.items
      : [];
  const items: LspCompletionItem[] = [];
  for (const raw of rawItems) {
    if (!isObject(raw) || typeof raw.label !== "string") {
      continue;
    }
    items.push({
      label: raw.label,
      kind: typeof raw.kind === "number" ? raw.kind : null,
      detail: typeof raw.detail === "string" ? raw.detail : null,
      sortText: typeof raw.sortText === "string" ? raw.sortText : null,
    });
  }
  return items;
}

function readHoverValue(result: unknown): string | null {
  if (result === null || result === undefined) {
    return null;
  }
  if (typeof result === "string") {
    return result;
  }
  if (!isObject(result)) {
    return null;
  }
  const contents: unknown = result.contents;
  if (typeof contents === "string") {
    return contents;
  }
  if (Array.isArray(contents)) {
    const parts = contents
      .map((part) => {
        if (typeof part === "string") {
          return part;
        }
        return isObject(part) && typeof part.value === "string" ? part.value : "";
      })
      .filter((part) => part.length > 0);
    return parts.length > 0 ? parts.join("\n\n") : null;
  }
  if (isObject(contents) && typeof contents.value === "string") {
    return contents.value;
  }
  return null;
}

export async function lspDiagnostics(
  compiler: LoadedCompiler,
  source: string,
  dialect: Dialect,
): Promise<LspDiagnosticsResult> {
  try {
    const { messages } = await runLspSession(compiler, source, dialect, null);
    return { diagnostics: publishedDiagnostics(messages), error: null };
  } catch (error) {
    return { diagnostics: [], error: errorText(error) };
  }
}

export async function lspCompletion(
  compiler: LoadedCompiler,
  source: string,
  dialect: Dialect,
  position: LspPosition,
): Promise<LspCompletionResult> {
  try {
    const { messages } = await runLspSession(compiler, source, dialect, {
      method: "textDocument/completion",
      position,
    });
    const response = responseFor(messages, REQUEST_ID);
    if (response === null) {
      return { items: [], error: "cagara lsp returned no completion response" };
    }
    const error = responseError(response);
    if (error !== null) {
      return { items: [], error };
    }
    return { items: readCompletionItems(response.result), error: null };
  } catch (error) {
    return { items: [], error: errorText(error) };
  }
}

export async function lspHover(
  compiler: LoadedCompiler,
  source: string,
  dialect: Dialect,
  position: LspPosition,
): Promise<LspHoverResult> {
  try {
    const { messages } = await runLspSession(compiler, source, dialect, {
      method: "textDocument/hover",
      position,
    });
    const response = responseFor(messages, REQUEST_ID);
    if (response === null) {
      return { value: null, error: "cagara lsp returned no hover response" };
    }
    const error = responseError(response);
    if (error !== null) {
      return { value: null, error };
    }
    return { value: readHoverValue(response.result), error: null };
  } catch (error) {
    return { value: null, error: errorText(error) };
  }
}
