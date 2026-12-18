export type LessonId =
  | "values"
  | "columns"
  | "pipeline"
  | "aggregate"
  | "joins"
  | "nulls"
  | "windows"
  | "report";

/** The translated, human-facing parts of a lesson. */
export interface LessonText {
  /** One-line title for the progress rail. */
  navTitle: string;
  /** Kicker above the lesson heading. */
  kicker: string;
  title: string;
  /** HTML paragraphs. Authored in the catalogs, never derived from user input. */
  body: string;
  /** HTML content for the "Try it" callout. */
  tryIt: string;
}

export interface Lesson extends LessonText {
  /** Stable id used in localStorage and the lesson rail. */
  id: LessonId;
  /** The starter program loaded into the editor. */
  code: string;
}

const USERS = `users : query { id = int, name = string, age = int, active = bool } =
  table "public" "users"`;

const ORDERS = `orders : query {
    id = int,
    user_id = int,
    amount = float,
    status = string,
    created_at = date
  } = table "public" "orders"`;

const BOTH_TABLES = `${USERS}

${ORDERS}`;

export const LESSONS: Lesson[] = [
  {
    id: "values",
    navTitle: "Queries are values",
    kicker: "Lesson 01 · The basics",
    title: "A query is just a value",
    body: `
      <p>Cagara is a small <strong>typed query language</strong> that compiles to SQL. A file is a list of definitions; each definition builds a value, and <code>main</code> is the value the compiler turns into a statement.</p>
      <p>Start with <code>values</code>, a table written out row by row. The <code>&amp;</code> operator feeds that table through a stage: <code>where</code> keeps matching rows, <code>select</code> chooses columns. There is no <code>SELECT … FROM</code> to assemble — the pipeline <em>is</em> the query.</p>
    `,
    tryIt: `Change <code>8.5</code> to <code>9.2</code> and watch the results shrink to Ada alone. Then add <code>{ id = 4, name = "Edsger", score = 8.7 }</code> to <code>people</code>; lower the threshold to bring him back.`,
    code: `people = values [
    { id = 1, name = "Ada", score = 9.5 },
    { id = 2, name = "Grace", score = 8.0 },
    { id = 3, name = "Alan", score = 9.1 }
  ]

main =
  people
  & where (.score > 8.5)
  & select { .name, .score }
`,
  },
  {
    id: "columns",
    navTitle: "Columns are checked",
    kicker: "Lesson 02 · Types",
    title: "The compiler knows your columns",
    body: `
      <p>A real table is declared with its row type. That annotation is the compiler’s source of truth — no connection, no live schema inspection. And because every stage carries its row type forward, <code>.age</code> is checked against the declaration before any SQL reaches the database.</p>
      <p>Misspell a column and Cagara points at it and lists the columns that do exist. The SQL and results panels update as you type.</p>
    `,
    tryIt: `In the <code>select</code> record, change <code>age = .age</code> to <code>age = .years</code>. Read the compiler error, then undo it to run the query again.`,
    code: `${USERS}

main =
  users
  & where .active
  & select { id = .id, name = .name, age = .age }
  & order [asc .age]
`,
  },
  {
    id: "pipeline",
    navTitle: "Build a pipeline",
    kicker: "Lesson 03 · Pipelines",
    title: "One query, a stack of stages",
    body: `
      <p><code>&amp;</code> applies the stage on the right to the query on the left. Each stage is an ordinary function — <code>where</code> filters, <code>select</code> projects, <code>order</code> sorts, <code>limit</code> pages — so stages compose in reading order and a query can be split at any point.</p>
      <p>The compiler handles the SQL shape: a filter after an aggregate becomes <code>HAVING</code>, a filter after a limit becomes a subquery, and so on. You keep thinking in pipelines.</p>
    `,
    tryIt: `Swap the last two stages so <code>&amp; limit 5</code> comes before <code>&amp; order [desc .amount, asc .order_id]</code>. The five rows are chosen first and then sorted — a different answer.`,
    code: `${ORDERS}

main =
  orders
  & where (.status == "paid")
  & where (.amount > 40.0)
  & select { order_id = .id, user_id = .user_id, amount = .amount, created_at = .created_at }
  & order [desc .amount, asc .order_id]
  & limit 5
`,
  },
  {
    id: "aggregate",
    navTitle: "Group and aggregate",
    kicker: "Lesson 04 · Aggregation",
    title: "Grouping is explicit",
    body: `
      <p><code>agg</code> reduces rows to groups. Mark each grouping key with <code>group</code>; every other field must be an aggregate. No guessing, no accidentally ungrouped column.</p>
      <p><code>sum</code> returns <code>maybe float</code> because a sum over no rows is SQL <code>NULL</code>, while <code>count</code> is always <code>int</code>. A <code>where</code> after <code>agg</code> filters the grouped rows, so the compiler emits <code>HAVING</code>.</p>
    `,
    tryIt: `Change <code>user_id = group .user_id</code> to <code>user_id = .user_id</code>. The compiler rejects the ungrouped column. Put <code>group</code> back to continue.`,
    code: `${ORDERS}

main =
  orders
  & where (.status == "paid")
  & agg {
    user_id = group .user_id,
    n = count,
    revenue = sum .amount
  }
  & where (.n >= 2)
  & order [desc (coalesce 0.0 .revenue), asc .user_id]
`,
  },
  {
    id: "joins",
    navTitle: "Join two tables",
    kicker: "Lesson 05 · Joins",
    title: "Say which side a column is on",
    body: `
      <p>In a join predicate, <code>.&lt;x</code> names a column of the left input and <code>.&gt;x</code> names one of the right. A bare <code>.x</code> inside the predicate is a helpful error, not a guess.</p>
      <p>After the join, columns are plain again. Where both sides share a name, the left keeps it and the right one is prefixed: both tables have an <code>id</code>, so the order’s id is <code>.right_id</code> when <code>users</code> is on the left.</p>
    `,
    tryIt: `Remove <code>&amp; where (.status == "paid")</code> and run it. Pending and refunded orders join too. Put it back to see only paid orders.`,
    code: `${BOTH_TABLES}

main =
  users
  & innerJoin orders (.<id == .>user_id)
  & select { order_id = .right_id, customer = .name, amount = .amount, status = .status }
  & where (.status == "paid")
  & order [desc .amount]
  & limit 8
`,
  },
  {
    id: "nulls",
    navTitle: "Handle nulls",
    kicker: "Lesson 06 · Nulls",
    title: "Null is part of the type",
    body: `
      <p>After a <code>leftJoin</code>, every column from the right side becomes <code>maybe</code>. A <code>maybe</code> value cannot be silently added to a number: the compiler makes you say what <code>NULL</code> means.</p>
      <p>Here the right side is narrowed to paid orders first. <code>countOf .user_id</code> counts real matches and returns <code>0</code> for users with none, while <code>coalesce 0.0</code> turns an empty sum into zero. Radia, who has no orders at all, still appears.</p>
    `,
    tryIt: `Replace <code>revenue = coalesce 0.0 (sum .amount)</code> with <code>revenue = (sum .amount) + 1.0</code>. The compiler refuses to add a number to a <code>maybe float</code>.`,
    code: `${BOTH_TABLES}

main =
  users
  & leftJoin (orders & where (.status == "paid")) (.<id == .>user_id)
  & agg {
    id = group .id,
    customer = group .name,
    paid_orders = countOf .user_id,
    revenue = coalesce 0.0 (sum .amount)
  }
  & order [asc .id]
`,
  },
  {
    id: "windows",
    navTitle: "Rank with windows",
    kicker: "Lesson 07 · Windows",
    title: "Compute across rows without collapsing them",
    body: `
      <p>A window function reads a set of related rows for each row. Describe the window with a spec — <code>partition</code>, <code>order</code>, and optionally <code>frame</code> — and use it as an ordinary expression inside <code>select</code>.</p>
      <p>SQL evaluates window functions after <code>WHERE</code>, so a window cannot appear in a filter directly. Compute <code>rn</code> in one stage, then filter that column in the next. The compiler enforces the ordering for you.</p>
    `,
    tryIt: `Change the window’s <code>order</code> from <code>[desc .created_at, desc .id]</code> to <code>[asc .created_at, asc .id]</code>. Now each user’s two oldest orders are kept instead of the two newest.`,
    code: `${ORDERS}

main =
  orders
  & select {
    id = .id,
    user_id = .user_id,
    amount = .amount,
    rn = rowNumber { partition = [.user_id], order = [desc .created_at, desc .id] }
  }
  & where (.rn <= 2)
  & order [asc .user_id, asc .rn]
`,
  },
  {
    id: "report",
    navTitle: "Ship a report",
    kicker: "Lesson 08 · Putting it together",
    title: "A report from everything you learned",
    body: `
      <p>Definitions are reusable: <code>paid</code> filters once, and <code>summary</code> groups it by user. Joining that summary to <code>users</code> with a <code>leftJoin</code> gives every user exactly one row, even those with no paid orders.</p>
      <p>Then <code>coalesce</code> removes the outer-join nulls and <code>rank</code> orders customers by revenue. Press <strong>Run</strong> to execute the report in the selected in-page database (DuckDB or PGlite): ten customers, one leaderboard.</p>
    `,
    tryIt: `Change <code>leftJoin</code> to <code>innerJoin</code>. Customers with no paid orders disappear. Change it back to see all ten again.`,
    code: `${BOTH_TABLES}

paid = orders & where (.status == "paid")

summary =
  paid
  & agg { user_id = group .user_id, revenue = sum .amount, n = count }

main =
  users
  & leftJoin summary (.<id == .>user_id)
  & select {
    id = .id,
    customer = .name,
    revenue = coalesce 0.0 .revenue,
    paid_orders = coalesce 0 .n,
    position = rank { order = [desc (coalesce 0.0 .revenue), asc .name] }
  }
  & order [asc .position, asc .customer]
`,
  },
];

export const DEFAULT_LESSON_ID = LESSONS[0]!.id;

export function lessonIndexById(id: string): number {
  const index = LESSONS.findIndex((lesson) => lesson.id === id);
  return index === -1 ? 0 : index;
}

export function lessonById(id: string): Lesson {
  return LESSONS[lessonIndexById(id)]!;
}
