// CodeMirror 6 setup for Cagara.
//
// The editor itself is local (syntax colouring, history, bracket matching);
// diagnostics, completion and hover come from the real `cagara lsp` server
// through `EditorLspServices`, which talks to the compiler worker.

import {
  autocompletion,
  completionKeymap,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  HighlightStyle,
  StreamLanguage,
  bracketMatching,
  indentOnInput,
  syntaxHighlighting,
} from "@codemirror/language";
import type { StringStream } from "@codemirror/language";
import { lintGutter, setDiagnostics as setLintDiagnostics } from "@codemirror/lint";
import type { Diagnostic as CodeMirrorDiagnostic } from "@codemirror/lint";
import { Compartment, EditorState } from "@codemirror/state";
import type { Text } from "@codemirror/state";
import {
  EditorView,
  drawSelection,
  dropCursor,
  highlightActiveLine,
  highlightActiveLineGutter,
  hoverTooltip,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import type { Tooltip } from "@codemirror/view";
import { tags as t } from "@lezer/highlight";

import { renderMarkdownLite } from "./lib";
import type { LspCompletionItem, LspDiagnostic, LspPosition } from "./types";

const KEYWORDS = new Set([
  "agg",
  "antiJoin",
  "as",
  "asc",
  "case",
  "desc",
  "distinct",
  "distinctAgg",
  "filtered",
  "frame",
  "fullJoin",
  "group",
  "import",
  "innerJoin",
  "leftJoin",
  "limit",
  "lookupJoin",
  "offset",
  "order",
  "over",
  "partition",
  "query",
  "rightJoin",
  "semiJoin",
  "table",
  "update",
  "values",
  "where",
  "select",
]);

const TYPES = new Set([
  "bool",
  "col",
  "date",
  "decimal",
  "expr",
  "float",
  "int",
  "json",
  "list",
  "maybe",
  "string",
  "timestamp",
  "win",
]);

const BUILTINS = new Set([
  "avg",
  "coalesce",
  "concat",
  "count",
  "countDistinct",
  "countOf",
  "denseRank",
  "ilike",
  "isNotNull",
  "isNull",
  "lag",
  "lead",
  "like",
  "lower",
  "max",
  "min",
  "over",
  "rank",
  "requirePresent",
  "rowNumber",
  "sum",
  "toDate",
  "toFloat",
  "toInt",
  "toTimestamp",
  "trim",
  "unnest",
  "upper",
  "wholePartition",
  "runningFrame",
  "rows",
  "unboundedPreceding",
  "unboundedFollowing",
  "currentRow",
  "preceding",
  "following",
]);

const cagaraLanguage = StreamLanguage.define<Record<string, never>>({
  token(stream: StringStream) {
    if (stream.match(/^\s+/)) {
      return null;
    }
    if (stream.match(/^--!?.*/)) {
      return "comment";
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"/)) {
      return "string";
    }
    if (stream.match(/^\d+\.\d+/)) {
      return "number";
    }
    if (stream.match(/^\d+/)) {
      return "number";
    }
    if (stream.match(/^\.<[A-Za-z_][A-Za-z0-9_]*/) || stream.match(/^\.>[A-Za-z_][A-Za-z0-9_]*/)) {
      return "propertyName";
    }
    if (stream.match(/^\.[A-Za-z_][A-Za-z0-9_]*/)) {
      return "propertyName";
    }
    const word = stream.match(/^[A-Za-z_][A-Za-z0-9_]*/);
    if (word) {
      const text = (word as RegExpMatchArray)[0];
      if (text === "true" || text === "false" || text === "nothing") {
        return "bool";
      }
      if (KEYWORDS.has(text)) {
        return "keyword";
      }
      if (TYPES.has(text)) {
        return "typeName";
      }
      if (BUILTINS.has(text) || /^[a-z][A-Za-z0-9]*$/.test(text) === false) {
        return "className";
      }
      return /^[A-Z]/.test(text) ? "className" : "variableName";
    }
    if (stream.match(/^(?:==|!=|<=|>=|&&|\|\||\+\+|<>|\?\?|>>>|<<<|->|[=<>+\-*/%&$])/)) {
      return "operator";
    }
    if (stream.match(/^[{}()[\],;:]/)) {
      return "punctuation";
    }
    stream.next();
    return null;
  },
});

const cagaraHighlight = HighlightStyle.define([
  { tag: t.keyword, color: "#ff9868", fontWeight: "550" },
  { tag: t.typeName, color: "#c9a6ff" },
  { tag: t.className, color: "#8bd5df" },
  { tag: t.variableName, color: "#e3e9dc" },
  { tag: t.propertyName, color: "#f4e3bd" },
  { tag: t.string, color: "#b8d98c" },
  { tag: t.number, color: "#f2c879" },
  { tag: t.bool, color: "#f2c879" },
  { tag: t.comment, color: "#6d7c70", fontStyle: "italic" },
  { tag: t.operator, color: "#ff8e6b" },
  { tag: t.punctuation, color: "#8b9a8d" },
]);

const cagaraTheme = EditorView.theme(
  {
    "&": {
      height: "100%",
      color: "#e3e9dc",
      backgroundColor: "#111713",
      fontSize: "13.5px",
    },
    ".cm-scroller": {
      fontFamily: "'JetBrains Mono Variable', ui-monospace, SFMono-Regular, Menlo, monospace",
      lineHeight: "1.7",
      padding: "14px 0 18px",
      overflow: "auto",
    },
    ".cm-content": {
      padding: "0 18px 0 8px",
      caretColor: "#ff8e6b",
    },
    ".cm-gutters": {
      backgroundColor: "#111713",
      color: "#4c5b50",
      border: "none",
      padding: "0 2px 0 10px",
      fontFamily: "'JetBrains Mono Variable', ui-monospace, monospace",
      fontSize: "12px",
    },
    ".cm-lineNumbers .cm-gutterElement": {
      padding: "0 8px 0 0",
      minWidth: "24px",
    },
    ".cm-activeLine": {
      backgroundColor: "rgba(255, 255, 255, 0.035)",
    },
    ".cm-activeLineGutter": {
      backgroundColor: "transparent",
      color: "#a7b6a6",
    },
    "&.cm-focused": {
      outline: "none",
    },
    ".cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection": {
      backgroundColor: "rgba(255, 142, 107, 0.24) !important",
    },
    ".cm-cursor, .cm-dropCursor": {
      borderLeftColor: "#ff8e6b",
      borderLeftWidth: "1.5px",
    },
    ".cm-matchingBracket": {
      backgroundColor: "rgba(139, 213, 223, 0.18)",
      outline: "1px solid rgba(139, 213, 223, 0.45)",
    },
    ".cm-nonmatchingBracket": {
      backgroundColor: "rgba(255, 110, 110, 0.2)",
    },
    ".cm-tooltip": {
      border: "1px solid #2d3b31",
      borderRadius: "10px",
      backgroundColor: "#18211a",
      color: "#e3e9dc",
      boxShadow: "0 18px 42px -18px rgba(0, 0, 0, 0.8)",
      overflow: "hidden",
    },
    ".cm-tooltip.cm-tooltip-autocomplete": {
      backgroundColor: "#18211a",
    },
    ".cm-tooltip.cm-tooltip-autocomplete > ul": {
      padding: "4px",
      maxHeight: "240px",
      fontFamily: "'JetBrains Mono Variable', ui-monospace, monospace",
      fontSize: "11.5px",
    },
    ".cm-tooltip.cm-tooltip-autocomplete > ul > li": {
      padding: "4px 7px",
      borderRadius: "6px",
      lineHeight: "1.55",
    },
    ".cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]": {
      backgroundColor: "rgba(255, 142, 107, 0.18)",
      color: "#ffffff",
    },
    ".cm-completionIcon": {
      color: "#8bd5df",
      paddingRight: "3px",
      opacity: "0.92",
    },
    ".cm-completionLabel": {
      color: "#e3e9dc",
    },
    ".cm-completionDetail": {
      marginLeft: "12px",
      color: "#819485",
      fontFamily: "'Inter Variable', sans-serif",
      fontSize: "10px",
      fontStyle: "normal",
    },
    ".cm-completionMatchedText": {
      color: "#ff9c70",
      fontWeight: "650",
      textDecoration: "none",
    },
    ".cm-tooltip-lint": {
      padding: "7px 10px",
      fontFamily: "'Inter Variable', sans-serif",
      fontSize: "11.5px",
    },
    ".cm-tooltip-lint .cm-diagnostic": {
      color: "#e3e9dc",
    },
    ".cm-diagnosticText": {
      color: "#e3e9dc",
    },
    ".cm-lint-marker": {
      width: "0.9em",
      height: "0.9em",
    },
  },
  { dark: true },
);

/** CodeMirror's linter bundle, converted from one LSP diagnostic. */
function toCodeMirrorDiagnostic(doc: Text, diagnostic: LspDiagnostic): CodeMirrorDiagnostic {
  const startLine = doc.line(Math.max(1, Math.min(doc.lines, diagnostic.range.start.line + 1)));
  const endLine = doc.line(Math.max(1, Math.min(doc.lines, diagnostic.range.end.line + 1)));
  const from = Math.max(
    0,
    Math.min(doc.length, startLine.from + Math.max(0, diagnostic.range.start.character)),
  );
  let to = Math.max(
    from,
    Math.min(doc.length, endLine.from + Math.max(0, diagnostic.range.end.character)),
  );
  if (to === from) {
    // A zero-width range has nothing to squiggle. Widen it to the identifier
    // around it, or one character, without ever leaving the document.
    const line = doc.lineAt(from);
    let widened = from;
    while (widened < line.to && /[A-Za-z0-9_]/.test(doc.sliceString(widened, widened + 1))) {
      widened++;
    }
    if (widened === from) {
      if (from < line.to) {
        widened = from + 1;
      } else if (from > line.from) {
        widened = from;
      }
    }
    to = widened;
  }
  return {
    from,
    to,
    severity: diagnostic.severity,
    message: diagnostic.message,
    source: diagnostic.source,
  };
}

/**
 * True when text before the cursor is inside a line comment or an
 * unterminated string. Completion and hover should stay quiet there; an
 * explicit completion request still asks the server.
 */
function suppressedAt(before: string): boolean {
  let inString = false;
  for (let i = 0; i < before.length; i++) {
    const ch = before[i];
    if (inString) {
      if (ch === "\\") {
        i++;
      } else if (ch === '"') {
        inString = false;
      }
    } else if (ch === '"') {
      inString = true;
    } else if (ch === "-" && before[i + 1] === "-") {
      return true;
    }
  }
  return inString;
}

function lspType(kind: number | null): string {
  switch (kind) {
    case 2: // Method
    case 3: // Function
      return "function";
    case 5: // Field
    case 10: // Property
      return "property";
    case 6: // Variable
    case 1: // Text
      return "variable";
    case 7: // Class
    case 8: // Interface
      return "class";
    case 9: // Module
      return "namespace";
    case 14: // Keyword
      return "keyword";
    default:
      return "text";
  }
}

function lspPositionAt(state: EditorState, pos: number): LspPosition {
  const line = state.doc.lineAt(pos);
  return { line: line.number - 1, character: pos - line.from };
}

export interface EditorLspServices {
  complete(source: string, position: LspPosition): Promise<LspCompletionItem[]>;
  hover(source: string, position: LspPosition): Promise<string | null>;
}

export interface CodeEditor {
  readonly view: EditorView;
  getCode(): string;
  setCode(code: string): void;
  /** Replace the inline diagnostics shown by the editor. */
  setDiagnostics(diagnostics: readonly LspDiagnostic[]): void;
  /** Localized accessible name for the editor surface. */
  setAriaLabel(label: string): void;
  focus(): void;
  destroy(): void;
}

export interface CodeEditorOptions {
  parent: HTMLElement;
  initialCode: string;
  ariaLabel: string;
  onChange: (code: string) => void;
  onRun: () => void;
  lsp: EditorLspServices;
}

export function createCodeEditor(options: CodeEditorOptions): CodeEditor {
  const { parent, initialCode, ariaLabel, onChange, onRun, lsp } = options;
  let applying = false;
  const ariaLabelCompartment = new Compartment();
  const contentAttributes = (label: string) =>
    EditorView.contentAttributes.of({
      spellcheck: "false",
      autocapitalize: "off",
      autocomplete: "off",
      "aria-label": label,
    });

  const completionSource = async (context: CompletionContext): Promise<CompletionResult | null> => {
    const { state, pos } = context;
    const line = state.doc.lineAt(pos);
    const before = state.doc.sliceString(line.from, pos);
    if (!context.explicit && suppressedAt(before)) {
      return null;
    }

    // `.x`, `.<x`, `.>x` and `alias.x` complete from the part after the dot;
    // a bare dot still asks the server so the list appears immediately.
    const dotted = context.matchBefore(/\.(?:[<>])?[A-Za-z_][A-Za-z0-9_]*$/);
    const bareDot = context.matchBefore(/\.(?:[<>])?$/);
    const word = context.matchBefore(/[A-Za-z_][A-Za-z0-9_]*$/);

    let from: number;
    if (dotted !== null) {
      from = dotted.from + (dotted.text.startsWith(".<") || dotted.text.startsWith(".>") ? 2 : 1);
    } else if (bareDot !== null) {
      if (!context.explicit && bareDot.from > 0) {
        const beforeDot = state.doc.sliceString(bareDot.from - 1, bareDot.from);
        if (/[0-9]/.test(beforeDot)) {
          // `1.` is a float literal, not field access.
          return null;
        }
      }
      from = pos;
    } else if (word !== null) {
      from = word.from;
    } else if (context.explicit) {
      from = pos;
    } else {
      return null;
    }

    const items = await lsp.complete(state.doc.toString(), lspPositionAt(state, pos));
    if (items.length === 0) {
      return null;
    }
    return {
      from,
      options: items.map((item) => ({
        label: item.label,
        type: lspType(item.kind),
        detail: item.detail ?? undefined,
        // LSP's sortText keeps field completion in declaration order.
        sortText: item.sortText ?? item.label,
      })),
      // Continuing to type letters filters this list locally; no need to spawn
      // another session for every keystroke of a name.
      validFor: /^[A-Za-z0-9_]*$/,
    };
  };

  const hoverSource = async (
    view: EditorView,
    pos: number,
    side: -1 | 1,
  ): Promise<Tooltip | null> => {
    const doc = view.state.doc;
    const anchor = Math.max(0, Math.min(doc.length, pos - (side < 0 ? 1 : 0)));
    const line = doc.lineAt(anchor);
    const before = doc.sliceString(line.from, anchor);
    if (suppressedAt(before)) {
      return null;
    }
    const ch = doc.sliceString(anchor, Math.min(anchor + 1, line.to));
    if (ch.length === 0 || !/[A-Za-z0-9_.<>]/.test(ch)) {
      return null;
    }
    const value = await lsp.hover(doc.toString(), lspPositionAt(view.state, anchor));
    if (value === null) {
      return null;
    }
    return {
      pos: anchor,
      end: anchor,
      above: false,
      create() {
        const dom = document.createElement("div");
        dom.className = "cm-cagara-hover";
        dom.innerHTML = renderMarkdownLite(value);
        return { dom };
      },
    };
  };

  const extensions = [
    lineNumbers(),
    highlightActiveLineGutter(),
    lintGutter(),
    highlightActiveLine(),
    drawSelection(),
    dropCursor(),
    history(),
    indentOnInput(),
    bracketMatching(),
    EditorState.tabSize.of(2),
    EditorView.lineWrapping,
    ariaLabelCompartment.of(contentAttributes(ariaLabel)),
    cagaraLanguage,
    syntaxHighlighting(cagaraHighlight),
    cagaraTheme,
    autocompletion({
      override: [completionSource],
      activateOnTyping: true,
      activateOnTypingDelay: 120,
      defaultKeymap: false,
      icons: true,
      maxRenderedOptions: 80,
    }),
    hoverTooltip(hoverSource, { hoverTime: 300, hideOnChange: true }),
    keymap.of([
      {
        key: "Mod-Enter",
        run: () => {
          onRun();
          return true;
        },
      },
      ...completionKeymap,
      ...defaultKeymap,
      ...historyKeymap,
      indentWithTab,
    ]),
    EditorView.updateListener.of((update) => {
      if (update.docChanged && !applying) {
        onChange(update.state.doc.toString());
      }
    }),
  ];

  const view = new EditorView({
    state: EditorState.create({ doc: initialCode, extensions }),
    parent,
  });

  return {
    view,
    getCode() {
      return view.state.doc.toString();
    },
    setCode(code: string) {
      const current = view.state.doc.toString();
      if (current === code) {
        return;
      }
      applying = true;
      view.dispatch({
        changes: { from: 0, to: current.length, insert: code },
        selection: { anchor: Math.min(view.state.selection.main.head, code.length) },
      });
      // The old diagnostics described the old document.
      view.dispatch(setLintDiagnostics(view.state, []));
      applying = false;
    },
    setAriaLabel(label: string) {
      view.dispatch({ effects: ariaLabelCompartment.reconfigure(contentAttributes(label)) });
    },
    setDiagnostics(diagnostics: readonly LspDiagnostic[]) {
      const mapped = diagnostics.map((diagnostic) =>
        toCodeMirrorDiagnostic(view.state.doc, diagnostic),
      );
      view.dispatch(setLintDiagnostics(view.state, mapped));
    },
    focus() {
      view.focus();
    },
    destroy() {
      view.destroy();
    },
  };
}
