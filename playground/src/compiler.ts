import type {
  AnalyzeOutcome,
  CompilerInfo,
  Dialect,
  LspCompletionResult,
  LspHoverResult,
  LspPosition,
  WorkerRequest,
  WorkerResponse,
} from "./types";

interface Pending<T> {
  resolve: (value: T) => void;
  reject: (error: Error) => void;
}

/**
 * A promise-shaped owner of the compiler Web Worker.
 *
 * The worker is booted once (the 8 MiB wasm module is fetched and compiled
 * once) and then answers analysis, completion and hover requests. Requests are
 * numbered so the UI can discard an answer that arrived after a newer
 * keystroke.
 */
export class CompilerClient {
  private readonly worker: Worker;
  private readonly readyPromise: Promise<CompilerInfo>;
  private readonly pendingAnalyze = new Map<number, Pending<AnalyzeOutcome>>();
  private readonly pendingCompletion = new Map<number, Pending<LspCompletionResult>>();
  private readonly pendingHover = new Map<number, Pending<LspHoverResult>>();
  private nextId = 1;

  constructor(wasmUrl: string, workerUrl: string) {
    // The worker is its own small bundle (built by `scripts/build.mjs` to
    // `assets/compiler.worker.js`) and is resolved against the page, not this
    // module's URL, so the dist works from any sub-path.
    this.worker = new Worker(workerUrl, {
      type: "module",
      name: "cagara-compiler",
    });

    let resolveReady!: (info: CompilerInfo) => void;
    let rejectReady!: (error: Error) => void;
    this.readyPromise = new Promise<CompilerInfo>((resolve, reject) => {
      resolveReady = resolve;
      rejectReady = reject;
    });

    this.worker.onmessage = (event: MessageEvent<WorkerResponse>) => {
      const message = event.data;
      if (message.type === "ready") {
        resolveReady({ version: message.version });
        return;
      }
      if (message.type === "fatal") {
        const error = new Error(message.message);
        rejectReady(error);
        this.rejectAll(error);
        return;
      }
      if (message.type === "analyzed") {
        const pending = this.pendingAnalyze.get(message.id);
        if (pending === undefined) {
          return;
        }
        this.pendingAnalyze.delete(message.id);
        pending.resolve({
          ok: message.ok,
          exitCode: message.exitCode,
          stdout: message.stdout,
          stderr: message.stderr,
          durationMs: message.durationMs,
          diagnostics: message.diagnostics,
          lspError: message.lspError,
        });
        return;
      }
      if (message.type === "completion") {
        const pending = this.pendingCompletion.get(message.id);
        if (pending === undefined) {
          return;
        }
        this.pendingCompletion.delete(message.id);
        pending.resolve({ items: message.items, error: message.error });
        return;
      }
      if (message.type === "hover") {
        const pending = this.pendingHover.get(message.id);
        if (pending === undefined) {
          return;
        }
        this.pendingHover.delete(message.id);
        pending.resolve({ value: message.value, error: message.error });
      }
    };

    this.worker.onerror = (event: ErrorEvent) => {
      const error = new Error(event.message || "the compiler worker crashed");
      rejectReady(error);
      this.rejectAll(error);
    };

    const init: WorkerRequest = { type: "init", wasmUrl };
    this.worker.postMessage(init);
  }

  get ready(): Promise<CompilerInfo> {
    return this.readyPromise;
  }

  /** Compile the source to SQL and collect LSP diagnostics for the editor. */
  async analyze(source: string, dialect: Dialect): Promise<AnalyzeOutcome> {
    await this.readyPromise;
    const id = this.nextId++;
    return new Promise<AnalyzeOutcome>((resolve, reject) => {
      this.pendingAnalyze.set(id, { resolve, reject });
      const request: WorkerRequest = { type: "analyze", id, source, dialect };
      this.worker.postMessage(request);
    });
  }

  /** Ask the Cagara language server for completions at a document position. */
  async complete(
    source: string,
    dialect: Dialect,
    position: LspPosition,
  ): Promise<LspCompletionResult> {
    await this.readyPromise;
    const id = this.nextId++;
    return new Promise<LspCompletionResult>((resolve, reject) => {
      this.pendingCompletion.set(id, { resolve, reject });
      const request: WorkerRequest = { type: "completion", id, source, dialect, position };
      this.worker.postMessage(request);
    });
  }

  /** Ask the Cagara language server for the hover text at a document position. */
  async hover(source: string, dialect: Dialect, position: LspPosition): Promise<LspHoverResult> {
    await this.readyPromise;
    const id = this.nextId++;
    return new Promise<LspHoverResult>((resolve, reject) => {
      this.pendingHover.set(id, { resolve, reject });
      const request: WorkerRequest = { type: "hover", id, source, dialect, position };
      this.worker.postMessage(request);
    });
  }

  private rejectAll(error: Error): void {
    for (const pending of this.pendingAnalyze.values()) {
      pending.reject(error);
    }
    this.pendingAnalyze.clear();
    for (const pending of this.pendingCompletion.values()) {
      pending.resolve({ items: [], error: error.message });
    }
    this.pendingCompletion.clear();
    for (const pending of this.pendingHover.values()) {
      pending.resolve({ value: null, error: error.message });
    }
    this.pendingHover.clear();
  }

  dispose(): void {
    this.rejectAll(new Error("the compiler was disposed"));
    this.worker.terminate();
  }
}
