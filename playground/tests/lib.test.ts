import { describe, expect, test } from "bun:test";

import {
  cleanSql,
  escapeHtml,
  formatDuration,
  highlightSql,
  parseDiagnostics,
  pluralize,
  renderMarkdownLite,
  stripAnsi,
} from "../src/lib";

describe("cleanSql", () => {
  test("removes the leading -- main banner", () => {
    const stdout = "-- main\nSELECT 1 AS n;\n";
    expect(cleanSql(stdout)).toBe("SELECT 1 AS n;");
  });

  test("keeps a later -- comment that belongs to the SQL", () => {
    const stdout = "-- main\nSELECT 1\n-- the source comment\n;\n";
    expect(cleanSql(stdout)).toBe("SELECT 1\n-- the source comment\n;");
  });

  test("empty output stays empty", () => {
    expect(cleanSql("\n")).toBe("");
  });

  test("strips ANSI colour codes before cleaning", () => {
    expect(cleanSql("\u001b[2m-- main\u001b[0m\nSELECT 1;")).toBe("SELECT 1;");
    expect(stripAnsi("\u001b[31merror\u001b[0m")).toBe("error");
  });
});

describe("parseDiagnostics", () => {
  const sample = [
    "<stdin>:2:24: error: no column `nope`; available: id, name",
    " 2 | main = people & where (.nope > 1)",
    "   |                        ^^^^^",
    "<stdin>:3:3: warning: this definition is unused",
    " 3 | helper = 1",
    "   |   ^^^^^^",
  ].join("\n");

  test("splits multiple diagnostics and keeps their source excerpts", () => {
    const diagnostics = parseDiagnostics(sample);
    expect(diagnostics).toHaveLength(2);

    expect(diagnostics[0]).toMatchObject({
      severity: "error",
      line: 2,
      column: 24,
      message: "no column `nope`; available: id, name",
    });
    expect(diagnostics[0]!.raw).toContain("2 | main = people & where (.nope > 1)");
    expect(diagnostics[0]!.raw).toContain("^^^^^");

    expect(diagnostics[1]).toMatchObject({
      severity: "warning",
      line: 3,
      column: 3,
      message: "this definition is unused",
    });
  });

  test("warnings and errors without a location still become cards", () => {
    expect(parseDiagnostics("<stdin>: error: `main` must be a query")).toEqual([
      {
        severity: "error",
        line: null,
        column: null,
        message: "`main` must be a query",
        raw: "<stdin>: error: `main` must be a query",
      },
    ]);
  });

  test("unrecognised stderr is kept instead of dropped", () => {
    const diagnostics = parseDiagnostics("something unexpected happened\nsecond line");
    expect(diagnostics).toHaveLength(1);
    expect(diagnostics[0]!.message).toBe("something unexpected happened");
    expect(diagnostics[0]!.raw).toBe("something unexpected happened\nsecond line");
  });

  test("empty stderr produces no diagnostics", () => {
    expect(parseDiagnostics("")).toEqual([]);
    expect(parseDiagnostics("  \n")).toEqual([]);
  });
});

describe("highlightSql", () => {
  test("escapes HTML and wraps tokens", () => {
    const html = highlightSql("SELECT 1 WHERE a < 'x' -- note");
    expect(html).toContain('<span class="tok-keyword">SELECT</span>');
    expect(html).toContain('<span class="tok-number">1</span>');
    expect(html).toContain("a &lt;");
    expect(html).toContain('<span class="tok-string">&#39;x&#39;</span>');
    expect(html).toContain('<span class="tok-comment">-- note</span>');
  });

  test("recognises function names by the following parenthesis", () => {
    const html = highlightSql("SELECT COALESCE(sum(x), 0) FROM t");
    expect(html).toContain('<span class="tok-function">COALESCE</span>');
    expect(html).toContain('<span class="tok-function">sum</span>');
  });

  test("does not interpret HTML injected through a literal", () => {
    const html = highlightSql("SELECT '<img src=x onerror=alert(1)>'");
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;img");
  });
});

test("small formatting helpers", () => {
  expect(escapeHtml(`<a href="x">'&</a>`)).toBe("&lt;a href=&quot;x&quot;&gt;&#39;&amp;&lt;/a&gt;");
  expect(formatDuration(0.4)).toBe("<1 ms");
  expect(formatDuration(12.3)).toBe("12 ms");
  expect(formatDuration(1250)).toBe("1.25 s");
  expect(pluralize(1, "row")).toBe("1 row");
  expect(pluralize(2, "row")).toBe("2 rows");
  expect(pluralize(0, "column")).toBe("0 columns");
});

describe("renderMarkdownLite", () => {
  test("renders fenced Cagara blocks and prose", () => {
    const markdown = [
      "```cagara",
      "orders : query { id = int }",
      "```",
      "---",
      "defined as",
      "`query`",
    ].join("\n");
    const html = renderMarkdownLite(markdown);
    expect(html).toContain('<pre class="hover-code"><code>orders : query { id = int }</code></pre>');
    expect(html).toContain("<p>defined as<br><code>query</code></p>");
    expect(html).not.toContain("<p>---</p>");
  });

  test("escapes HTML in code and prose", () => {
    const html = renderMarkdownLite("```cagara\nvalue = \"<script>\"\n```\n\n<script>alert(1)</script>");
    expect(html).not.toContain("<script>");
    expect(html).toContain("&lt;script&gt;");
  });

  test("separates prose paragraphs and horizontal rules", () => {
    const html = renderMarkdownLite("one\n\ntwo\n\n---\n\nthree");
    expect(html).toContain("<p>one</p><p>two</p>");
    expect(html).toContain('<hr class="hover-rule">');
    expect(html).toContain("<p>three</p>");
  });
});
