import type { Diagnostic } from "./types";

const ANSI_ESCAPE = /\u001b\[[0-9;]*m/g;

/** Remove terminal colour codes, in case a compiler build emits them. */
export function stripAnsi(text: string): string {
  return text.replace(ANSI_ESCAPE, "");
}

export function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

/**
 * The SQL alone, without the `-- main` banner the CLI prints.
 *
 * The banner is useful in a terminal and wrong in a results tab: it is not
 * part of the statement and would be copied along with it. Only the leading
 * banner line is removed.
 */
export function cleanSql(stdout: string): string {
  const lines = stripAnsi(stdout).trim().split("\n");
  if (lines.length > 0 && lines[0]!.trimStart().startsWith("--")) {
    lines.shift();
  }
  return lines.join("\n").trim();
}

const DIAGNOSTIC_HEADER = /^(?:<stdin>|.+?):(\d+):(\d+): (error|warning): (.*)$/;
const DIAGNOSTIC_HEADER_NO_LOCATION = /^(?:<stdin>|.+?): (error|warning): (.*)$/;
const BARE_DIAGNOSTIC = /^(error|warning): (.*)$/;

interface Draft {
  severity: "error" | "warning";
  line: number | null;
  column: number | null;
  message: string;
  lines: string[];
}

/**
 * Split `cagara`'s stderr into diagnostic cards.
 *
 * A block starts at a header such as
 * `<stdin>:2:24: error: no column ...` and keeps the following source excerpt
 * and caret lines. Diagnostics are displayed from `<stdin>`, because the
 * compiler reads the editor buffer through stdin.
 */
export function parseDiagnostics(stderr: string): Diagnostic[] {
  const text = stripAnsi(stderr).trimEnd();
  if (text.trim().length === 0) {
    return [];
  }

  const drafts: Draft[] = [];
  let current: Draft | null = null;

  const start = (severity: "error" | "warning", line: number | null, column: number | null, message: string, raw: string) => {
    current = { severity, line, column, message, lines: [raw] };
    drafts.push(current);
  };

  for (const line of text.split("\n")) {
    const withLocation = DIAGNOSTIC_HEADER.exec(line);
    if (withLocation) {
      start(
        withLocation[3] as "error" | "warning",
        Number(withLocation[1]),
        Number(withLocation[2]),
        withLocation[4]!,
        line,
      );
      continue;
    }

    const noLocation = DIAGNOSTIC_HEADER_NO_LOCATION.exec(line);
    if (noLocation) {
      start(noLocation[1] as "error" | "warning", null, null, noLocation[2]!, line);
      continue;
    }

    const bare = BARE_DIAGNOSTIC.exec(line);
    if (bare) {
      start(bare[1] as "error" | "warning", null, null, bare[2]!, line);
      continue;
    }

    if (current === null) {
      // Unrecognised stderr still needs to be shown, not dropped.
      start("error", null, null, line.trim(), line);
    } else {
      (current as Draft).lines.push(line);
    }
  }

  return drafts.map((draft) => ({
    severity: draft.severity,
    line: draft.line,
    column: draft.column,
    message: draft.message,
    raw: draft.lines.join("\n").trimEnd(),
  }));
}

const SQL_KEYWORDS = new Set([
  "ALL",
  "AND",
  "AS",
  "ASC",
  "BETWEEN",
  "BY",
  "CASE",
  "CAST",
  "CROSS",
  "CURRENT",
  "DESC",
  "DISTINCT",
  "ELSE",
  "END",
  "EXCEPT",
  "EXISTS",
  "FALSE",
  "FILTER",
  "FIRST",
  "FOLLOWING",
  "FROM",
  "FULL",
  "GROUP",
  "HAVING",
  "IN",
  "INNER",
  "INTERSECT",
  "INTO",
  "IS",
  "JOIN",
  "LAST",
  "LEFT",
  "LIKE",
  "LIMIT",
  "NOT",
  "NULL",
  "NULLS",
  "OFFSET",
  "ON",
  "OR",
  "ORDER",
  "OUTER",
  "OVER",
  "PARTITION",
  "PRECEDING",
  "QUALIFY",
  "RANGE",
  "RECURSIVE",
  "RIGHT",
  "ROW",
  "ROWS",
  "SELECT",
  "THEN",
  "TRUE",
  "UNBOUNDED",
  "UNION",
  "UNNEST",
  "USING",
  "VALUES",
  "WHEN",
  "WHERE",
  "WINDOW",
  "WITH",
]);

const SQL_TYPES = new Set([
  "BIGINT",
  "BOOLEAN",
  "DATE",
  "DECIMAL",
  "DOUBLE",
  "FLOAT",
  "INTEGER",
  "INTERVAL",
  "JSON",
  "SMALLINT",
  "TEXT",
  "TIMESTAMP",
  "TINYINT",
  "VARCHAR",
]);

const SQL_TOKEN = /(--[^\n]*|'(?:[^']|'')*'|"(?:[^"]|"")*"|\b\d+(?:\.\d+)?\b|[A-Za-z_][A-Za-z0-9_]*)/g;

/**
 * A tiny SQL highlighter for the read-only SQL tab. It is deliberately
 * regex-based: the compiler owns SQL correctness, this only makes the output
 * pleasant to read, and it must never throw on a partial statement.
 */
export function highlightSql(sql: string): string {
  let html = "";
  let last = 0;
  SQL_TOKEN.lastIndex = 0;
  for (let match = SQL_TOKEN.exec(sql); match !== null; match = SQL_TOKEN.exec(sql)) {
    html += escapeHtml(sql.slice(last, match.index));
    const token = match[0];
    const upper = token.toUpperCase();
    const next = sql[match.index + token.length] ?? "";
    let cls: string | null = null;
    if (token.startsWith("--")) {
      cls = "tok-comment";
    } else if (token.startsWith("'")) {
      cls = "tok-string";
    } else if (token.startsWith('"')) {
      cls = "tok-ident";
    } else if (/^\d/.test(token)) {
      cls = "tok-number";
    } else if (SQL_KEYWORDS.has(upper)) {
      cls = "tok-keyword";
    } else if (SQL_TYPES.has(upper)) {
      cls = "tok-type";
    } else if (next === "(") {
      cls = "tok-function";
    }
    html += cls === null ? escapeHtml(token) : `<span class="${cls}">${escapeHtml(token)}</span>`;
    last = match.index + token.length;
  }
  html += escapeHtml(sql.slice(last));
  return html;
}

export function formatDuration(ms: number): string {
  if (ms < 1) {
    return "<1 ms";
  }
  if (ms < 1000) {
    return `${Math.round(ms)} ms`;
  }
  return `${(ms / 1000).toFixed(2)} s`;
}

export function pluralize(count: number, singular: string, plural = `${singular}s`): string {
  return `${count} ${count === 1 ? singular : plural}`;
}

function formatHoverInline(text: string): string {
  // Split on `code` spans first so markdown inside a code span is never touched.
  return text
    .split(/(`[^`]*`)/g)
    .map((part) => {
      if (part.length >= 2 && part.startsWith("`") && part.endsWith("`")) {
        return `<code>${escapeHtml(part.slice(1, -1))}</code>`;
      }
      return escapeHtml(part).replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
    })
    .join("");
}

function formatHoverProse(block: string): string {
  const trimmed = block.trim();
  if (trimmed.length === 0) {
    return "";
  }
  return trimmed
    .split(/^[ \t]*---[ \t]*$/m)
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0)
    .map((segment) =>
      segment
        .split(/\n\s*\n/)
        .map((paragraph) => `<p>${formatHoverInline(paragraph).replace(/\n/g, "<br>")}</p>`)
        .join(""),
    )
    .join('<hr class="hover-rule">');
}

/**
 * Render the Markdown subset `cagara lsp` sends for hover.
 *
 * The server emits fenced code blocks (signatures), `---` separators and prose
 * with inline code. This walks fenced blocks, escapes everything else and
 * leaves arbitrary HTML inert, so untrusted source text in a hover can never
 * become markup.
 */
export function renderMarkdownLite(markdown: string): string {
  const fence = /```[^\n]*\n([\s\S]*?)```/g;
  let html = "";
  let last = 0;
  let match = fence.exec(markdown);
  while (match !== null) {
    html += formatHoverProse(markdown.slice(last, match.index));
    html += `<pre class="hover-code"><code>${escapeHtml(match[1]!.replace(/\n$/, ""))}</code></pre>`;
    last = fence.lastIndex;
    match = fence.exec(markdown);
  }
  html += formatHoverProse(markdown.slice(last));
  return html;
}
