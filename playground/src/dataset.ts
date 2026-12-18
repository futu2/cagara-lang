// The tiny in-browser database the tutorial queries.
//
// `public.users` and `public.orders` deliberately mirror the table declarations
// used throughout Cagara's own documentation (`table "public" "users"`).
// The same seed runs in both in-page engines: DuckDB and PGlite (PostgreSQL).
// Every statement is valid SQL in both, so `DOUBLE PRECISION` is used where
// DuckDB would accept a bare `DOUBLE`. The Cagara compiler never sees this data:
// it only checks the declarations in the tutorial source, and the selected
// engine executes the SQL those declarations compile to.

export interface DatasetTable {
  schema: string;
  name: string;
  qualified: string;
  description: string;
  columns: { name: string; type: string }[];
}

export const DATASET_TABLES: DatasetTable[] = [
  {
    schema: "public",
    name: "users",
    qualified: "public.users",
    description: "Ten people. Radia has no orders, which is useful for outer joins.",
    columns: [
      { name: "id", type: "int" },
      { name: "name", type: "string" },
      { name: "age", type: "int" },
      { name: "active", type: "bool" },
    ],
  },
  {
    schema: "public",
    name: "orders",
    qualified: "public.orders",
    description: "Twenty-four orders across nine users, in paid, pending, refunded and cancelled states.",
    columns: [
      { name: "id", type: "int" },
      { name: "user_id", type: "int" },
      { name: "amount", type: "float" },
      { name: "status", type: "string" },
      { name: "created_at", type: "date" },
    ],
  },
];

export const DATASET_STATEMENTS: string[] = [
  `CREATE SCHEMA IF NOT EXISTS public`,
  `CREATE TABLE public.users (
    id INTEGER,
    name VARCHAR,
    age INTEGER,
    active BOOLEAN
  )`,
  `INSERT INTO public.users (id, name, age, active) VALUES
    (1, 'Ada Lovelace', 36, true),
    (2, 'Grace Hopper', 41, true),
    (3, 'Alan Turing', 38, true),
    (4, 'Katherine Johnson', 44, true),
    (5, 'Linus Torvalds', 52, false),
    (6, 'Margaret Hamilton', 39, true),
    (7, 'Tim Berners-Lee', 55, false),
    (8, 'Barbara Liskov', 47, true),
    (9, 'Ken Thompson', 50, true),
    (10, 'Radia Perlman', 42, true)`,
  `CREATE TABLE public.orders (
    id INTEGER,
    user_id INTEGER,
    amount DOUBLE PRECISION,
    status VARCHAR,
    created_at DATE
  )`,
  `INSERT INTO public.orders (id, user_id, amount, status, created_at) VALUES
    (1, 1, 129.90, 'paid', DATE '2025-01-05'),
    (2, 1, 49.50, 'paid', DATE '2025-01-18'),
    (3, 1, 24.00, 'pending', DATE '2025-02-02'),
    (4, 2, 85.00, 'paid', DATE '2025-01-09'),
    (5, 2, 190.25, 'paid', DATE '2025-02-14'),
    (6, 2, 60.00, 'refunded', DATE '2025-02-20'),
    (7, 3, 39.99, 'paid', DATE '2025-01-12'),
    (8, 3, 75.50, 'paid', DATE '2025-01-25'),
    (9, 3, 140.00, 'paid', DATE '2025-02-28'),
    (10, 4, 22.00, 'pending', DATE '2025-01-15'),
    (11, 4, 310.00, 'paid', DATE '2025-02-08'),
    (12, 4, 18.75, 'paid', DATE '2025-03-01'),
    (13, 5, 55.00, 'cancelled', DATE '2025-01-20'),
    (14, 5, 95.00, 'paid', DATE '2025-02-11'),
    (15, 6, 72.25, 'paid', DATE '2025-01-07'),
    (16, 6, 45.00, 'paid', DATE '2025-02-17'),
    (17, 6, 130.00, 'paid', DATE '2025-02-26'),
    (18, 7, 29.99, 'paid', DATE '2025-01-30'),
    (19, 8, 160.00, 'paid', DATE '2025-02-04'),
    (20, 8, 45.00, 'refunded', DATE '2025-02-22'),
    (21, 8, 88.00, 'paid', DATE '2025-03-03'),
    (22, 9, 33.50, 'paid', DATE '2025-01-22'),
    (23, 9, 210.75, 'paid', DATE '2025-02-13'),
    (24, 9, 64.00, 'pending', DATE '2025-03-05')`,
];
