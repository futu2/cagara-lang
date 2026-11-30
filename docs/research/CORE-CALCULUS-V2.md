# 核心演算 v2：从 kinds 出发

> 本文件**替换** `CORE-CALCULUS.md` 的部分内容（不是全部覆盖：那份额外的
> 设计原则、laws、扩展清单仍然有效）。差异在于：这一份**从实现的审计
> （`TYPE-SYSTEM-AUDIT.md`）出发**，每一条规则都注明它对应实现里的哪个
> 机制，或者是对实现的**修正**。
>
> 写法遵循 Haskell 传统：先 kinds，再 types，再 terms，再 typing，
> 每步只引入必要的概念。

---

## 0. 为什么要重写

现有草案的 typing 规则是理想化的：它写 `Γ ⊢ e : Expr g r a`，`g` 是显式
的。但实现里 **`g` 是隐式的类型参数**（审计 §2）：`expr ?r a` 在内部变成
`expr g ?r a`，`g` 由上下文推断。

如果论文的规则与实现不同，那论文描述的不是这个语言。所以这份演算先解决
一件事：**让 `g` 在语法上可见**。其余规则尽量与实现对齐。

---

## 1. Kinds

```text
K ::= Type
    | Row
    | Phase
    | KeyMap
    | ValueMap
    | Nat
```

比实现多一个 `Phase`（实现里 `Kind` 只有 4 个，phase 被塞进 `Con("expr")`
的第 0 个参数），多一个 `Nat`（实现的 `Ty::Nat` 没有 kind）。

### 1.1 每个 kind 的居民

| Kind | 居民 | 实现里的对应 |
|---|---|---|
| `Type` | `int` `float` `string` `bool` `date` `timestamp` `decimal p s` `maybe A` `list A` `expr g r a` `agg χ` `win χ` `query r` | `Con`，`Fun` |
| `Row` | `{ l₁ : T₁, …, lₙ : Tₙ }`, 行变量 `r` | `Row`, `Empty`, `Var` with `Kind::Row` |
| `Phase` | `const` `row` `agg` `win` | 实现的 `Ty::Con("const"/"row"/"agg"/"win", [])` |
| `KeyMap` | `id` `prefix "s"` `suffix "s"` `compose f g` | `MapKey`, `KeyAffix` |
| `ValueMap` | `nullable` `nonnull` | `MapValue`, `Ty::Sym` |
| `Nat` | `0` `1` `2` … | `Ty::Nat` |

**判据**：`expr` 的第一个参数必须是 `Phase` kind，第二个必须是 `Row` kind，
第三个必须是 `Type` kind。这是实现里缺失的检查（审计 §1.1）。

### 1.2 关键决定：`Phase` 是 kind，不是类型

理由：phase 不是值的类型，它**索引**类型。`expr` 是三个参数的构造子，
两个索引（phase、row）一个内容（值类型）。

如果 phase 是 `Type` kind 的居民，那么 `expr row r int` 和 `expr int r int`
都良构，但后者无意义。把它放在 `Phase` kind 里，kind 检查就排除它。

**这直接对应审计 §8.1 的方案 C。**

---

## 2. Types

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s              p, s ∈ Nat
       | maybe A
       | list A
       | expr g r A               g : Phase, r : Row
       | agg A                    A 必须是 expr 形
       | win A                    A 必须是 expr 形
       | query r                  r : Row
       | A -> B
```

行：

```text
r, s ::= ⟨⟩                     空行
       | ⟨l₁ : T₁, …, lₙ : Tₙ | r⟩   行扩展，r 是尾部（Empty 或变量）
```

### 2.1 `expr` 的 phase 是索引，不是参数

三个位置的含义不同：

- `g` —— 值在哪个阶段可用（`const`/`row`/`agg`/`win`）
- `r` —— 读哪一行
- `A` —— 求值得到的类型

这与实现一致（`expr` 内部就是 `Con("expr", [g, r, a])`），差别只在**语法
让 `g` 可见**。

### 2.2 `agg`/`win` 作为独立构造子（修正）

实现里 `agg`/`win` 是 `expr` 的 phase 取值，`Con("agg", [inner])` 也存在
（`ty.rs:608`）。为保持实现兼容，本演算规定：

```text
agg ⟨ e : expr row r A ⟩  ⟹  expr agg r A      (合并)
```

即 `agg` 是 `expr agg` 的语法糖。**但 surface 上两者都可写**，因为
`agg` 形式在 prelude 的构造器签名里被大量使用（`_&*_ : query ?r -> agg (expr ?r (row ?s)) -> query ?s`）。

论文里应把它写成：`agg` 不是独立类型，是 `expr` 的一个 phase 的直观别名。
这与审计 §7 第 7 条对齐。

---

## 3. Phase 代数

把 `mix` 定义为**部分**函数（审计 §3.1，已实测）：

```text
mix : Phase × Phase ⇀ Phase

mix const p = p
mix p const = p
mix row row = row
mix agg agg = agg
mix win win = win
mix row win = win
mix win row = win
-- 其余无定义
```

### 3.1 结构定理

**命题 1**：`(Phase, mix)` 是交换的、结合的（在定义处），`const` 是单位元。

**命题 2**：定义部分的偏序

```
  const ≤ row ≤ win
  const ≤ agg
```

`agg` 与 `row`、`win` **不可比较**，故 `row ⊔ agg` 与 `agg ⊔ win` **无定义**。

**证明**：由 `mix` 的表格直接读出；交换/结合性是 16 格的有限枚举
（审计 §3.1 实测：非对称 0，非结合 0）。

### 3.2 无定义的语义解释

`mix row agg` 无定义**不是**实现偷懒，而是一条语义事实：

> 聚合消费一整个组，行表达式读单行。一个表达式不能同时读"这一行"和
> "整组"——那需要先决定读哪个。

所以 `mix` 的无定义点正是语言的**类型错误来源**。这解释了为什么
`.amount + sum .amount` 报错，而且报告是 "aggregates cannot nest or mix
with ungrouped columns"。

**论文写法**：把这句语义事实作为公理，`mix` 是它的形式化。

### 3.3 表格与实现一致（实测）

四条代表性用例，全部在 `cagara 0.5.1` 上跑过：

| 表达式 | `mix` | 实现 |
|---|---|---|
| `.a + sum .a`（row + agg） | 无定义 | `error: aggregates cannot mix with ungrouped columns` ✅ |
| `coalesce 0 (sum .a) + rank {..}`（agg + win） | 无定义 | `error: mixes an aggregate with a window function` ✅ |
| `coalesce 0 (sum .a) + 1`（agg + const） | `agg` | 生成 `COALESCE(SUM(a), 0) + 1` ✅ |
| `ifThenElse true 1 2`（const + row） | `row` | 生成 ✅ |

**注意第二行**：`agg + win` 的错误刻意和 `row + agg` 不同（"use `agg` first,
then `select` the window" vs "wrap columns in `group`"）。这说明两处无定义
有**不同的修复建议**，论文应把它们写成两个不同的错误类别，而不是笼统的
"phase 冲突"。

---

## 4. Terms 与 Typing

### 4.1 表达式

```text
Γ, (r.l : A) ⊢ e : expr g r A
────────────────────────────── (Field)
Γ ⊢ .l : expr g r A

Γ ⊢ e₁ : expr g r A     Γ ⊢ e₂ : expr g r A     A has Num
──────────────────────────────────────────────────────────── (Arith)
Γ ⊢ e₁ + e₂ : expr g r A

Γ ⊢ p : expr g r bool    Γ ⊢ a : expr g r A    Γ ⊢ b : expr g r A
───────────────────────────────────────────────────────────────── (If)
Γ ⊢ if p then a else b : expr g r A

Γ ⊢ e : expr row r A
───────────────────── (Agg)
Γ ⊢ agg e : expr agg r A
```

**`(Agg)` 是新增的**：实现里由 `Cons` 在阶段边界处强制，演算里写成
一条规则。

### 4.2 隐式转换（subsumption）

审计 §4 的四条 `coerce` 写成两种规则：

```text
s ∈ {int, float, string, bool, date, timestamp}
────────────────────────────────────────────── (ScalarToExpr)
Γ ⊢ e : s   ⟹   Γ ⊢ e : expr g r s

Γ ⊢ e : expr row r A     g ≤ row
──────────────────────────────────── (PhaseSub)
Γ ⊢ e : expr g r A
```

第二条用 §3 的偏序：`const ≤ row ≤ win`，`const ≤ agg`。

**注意 `const ≤ win` 是否成立**：由 `const ≤ row ≤ win` 的传递性，成立。
实现里 `mix const win = win` 与之一致。

### 4.3 字面量提升

```text
──────────────────────────── (LitInt)
Γ ⊢ n : int        （n 是整数字面量）

Γ ⊢ n : int  ⟹  Γ ⊢ n : float
Γ ⊢ n : int  ⟹  Γ ⊢ n : decimal p s
Γ ⊢ s : string ⟹ Γ ⊢ s : date        （s 是日期形状的字符串字面量）
Γ ⊢ s : string ⟹ Γ ⊢ s : timestamp
```

**`bool` 无规则**（实测：`q : expr ?r int = true` 报 `expected int, found bool`）。

`int`/`string` 到未知类型的提升在实现里是延迟约束（`Cons::Lit`），演算里
写成一条待定规则：

```text
  Γ ⊢ n : int    τ 未知
  ───────────────────────── (LitDefault)
  n : τ  ⟹  解 τ = int   （若约束求解结束 τ 仍未知）
```

这是 HM 默认化的一个实例，论文可归入"字面量多态"一节。

### 4.4 查询

```text
Γ ⊢ q : query r
Γ ⊢ e : expr row r s
──────────────────────── (Select)
Γ ⊢ q & select e : query s

Γ ⊢ q : query r
Γ ⊢ p : expr row r bool
────────────────────────── (Where)
Γ ⊢ q & where p : query r

Γ ⊢ q : query r     Γ ⊢ f : expr row r (row s)
──────────────────────────────────────────────── (Update)
Γ ⊢ q & update f : query (merge r s)
```

这三条对应 prelude 的 `_&=_`、`_&?_`、`_&+_`。

---

## 5. 约束系统（实现的 13 种 `Cons`）

这是审计里认为**最可发表**的部分，也是现有草案完全缺失的。

### 5.1 为什么需要约束

`select` 的参数字型是 `expr ?r (row ?s)`：每个字段是表达式，输出行要由
字段算出。HM 的类型箭头表达不了"字段名决定输出行的标签"。

实现的解法是**延迟约束**：推断时只生成约束，最后统一求解。

### 5.2 约束语言

```text
C ::= Overload(name, cands, target)
    | Filter(pred, row)
    | Project(fields, input, output)
    | Update(fields, input, output)
    | JoinOn(left, right, pred)
    | Set(kind, left, right)
    | Lit(literal, target)
    | Ascribe(expr, type)
    | Within(fields, row)
    | Omit(row, key)
    | Merge(left, right, output)
    | MapValue(mapper, row, output)
    | JoinOut(side)
```

### 5.3 生成与求解

```text
Γ ⊢ e : τ  ⇝  (τ', C)          推断产出类型与约束
C 可满足  ⟹  Γ ⊢ e : τ'         求解成功即类型正确
```

求解是**分派**（`step_*`）：每个 `Cons` 有对应的消解规则，消解后可能产生
新约束，直到不动点。**这保证了可判定性**（无递归展开、无自由生成）。

### 5.4 论文可以主张的定理

**定理（约束可判定性）**：约束求解在有限步内终止。

**理由**（需要仔细证明）：每个 `step_*` 都消去一个约束或把它归约成
更小的约束；`Overload` 的候选集有限；`Merge`/`MapValue` 作用在有限行上。

**这是最需要严谨处理的地方**——实现的 `solve` 是循环，论文要给出测度
（measure）证明终止。

---

## 6. 与实现的分歧与修正计划

| # | 演算 | 实现 | 动作 |
|---|---|---|---|
| 1 | `Phase` 是 kind | 不是 kind | 加 kind 检查 |
| 2 | `expr g r a` 显式 | `expr ?r a` 隐式推断 | **改语法**（见 §7） |
| 3 | subsumption 规则 | `coerce` 4 条 | 对齐，补 `decimal` 缺的规则 |
| 4 | 约束语言形式化 | 13 种 `Cons` | 为 `solve` 写终止测度 |
| 5 | 重载为启发式（审计 §10） | 评分 | **需要决定性替换** |

### 6.1 第 5 条的具体方案

实现的评分无法形式化。演算里提出：

```text
prefer(p, q)  ⟺  p 比 q 更具体（偏序）

具体性偏序：
  expr ?r A  <:  expr ?r (maybe A)      （非 null 更具体）
  A          <:  expr ?r A              （值比表达式更具体）
  expr ?r A  <:  expr ?r B   若 A <: B
```

**定理（重载唯一性）**：若 `C` 中有一个候选严格最具体，选它；否则报歧义。

这**改变了现有行为**（现在是打分取最高，分数相等时静默取某个）。论文要
诚实说明这一点，并给出受影响的程序类别。

---

## 7. `expr` 的语法：三个选项

（见审计 §8.1，此处给出完整形式。）

### A. 显式 phase

```cagara-fragment
f : expr row ?r int
g : expr agg ?r int
```

- 优点：语法即语义。
- 缺点：prelude 全部要改；`_+_` 要写三组重载（现在是隐式推断的）。

### B. 外层构造器

```cagara-fragment
f : expr ?r int
g : agg (expr ?r int)
```

- 优点：`expr` 单义。
- 缺点：`_+_` 要同时接受两种，需要子类型或重载。

### C. 显式 kind 量化

```cagara-fragment
_+_ : ∀ (g : Phase). expr g ?r int -> expr g ?r int -> expr g ?r int
```

- 优点：**唯一能解释"`_+_` 对 row 和 agg 都成立"**，与实现行为一致。
- 缺点：需要 kinds 与显式量化（工作量最大）。

**选择 C。** 理由：它不需要改变任何用户写法（`expr ?r int` 仍可写，
`g` 默认量化），只是让 `g` 成为真正的类型变量，而不是隐式的统一变量。

**实现路径**：
1. 加 `Kind::Phase` 与 kind 检查（低风险，只加检查）
2. surface 的 `expr ?r a` 解释为 `expr ?g ?r a`，`?g` 是新 kinded 变量
3. phase 变量参与统一，但**在签名里被量化**（不再由上下文决定）

第 3 步是关键：现在 `conv` 的 `phase` 参数来自调用者，改成
**每个 `expr` 注解自带一个绑定**。

---

## 8. 待办

1. `solve` 的终止测度（§5.4）
2. 重载偏序替换评分后，哪些程序行为改变（§6.1）
3. 行多态 `??r` 与标准 row-polymorphism 的等价性证明（审计 §5）
4. 把本文件与 `CORE-CALCULUS.md` 的 laws 章节对齐

---

## 9. 第一处实现修正：`const` 没有实体

### 现状（实测）

演算 §1.1 说 `const` 是 `Phase` kind 的居民，写作 `con("const")`。**实现里
不是这样。**

`grep '"const"' crates/cagara-hir/src/check/` 只有一处命中
（`infer.rs:2958`），在 `is_row_free` 里：

```rust
matches!(self.resolve(&ea[0]),
         Ty::Con("row", _) | Ty::Con("const", _) | Ty::Var(_))
```

而 `con("const")` **从未被构造过**。真正表示"常量"的是 `value_phase`
（`infer.rs:2978`）返回的 **`None`**：

```rust
fn value_phase(&self, t: &Ty) -> Option<Ty> {
    match self.resolve(t) {
        Ty::Con("expr", ea) => Some(ea[0].clone()),   // 有 phase
        Ty::Con("agg", _)   => Some(con("agg")),
        Ty::Con("win", _)   => Some(con("win")),
        _ => None,                                     // ← 常量走这里
    }
}
```

注释说得很清楚：*"A constant has none, which is why `None` here is fine:
constants are allowed at every place."*

### 两种表示的选择

**表示 A（现在是实现的）**：`const` 用 `None` 表示"无 phase"。

- 优点：`mix` 不必处理 `const`，因为 `pure` 值不参与 phase 检查。
- 缺点：`Phase` 不是一个完备的 kind——它只有 3 个居民，第 4 个用 `Option` 的
  `None` 表示。**演算 §1.1 的"6 个 kind"和 §3 的"`const` 是单位元"就都不成立**。

**表示 B（演算主张的）**：`const` 是 `con("const")`，与其它三个并列。

- 优点：`Phase` 是完备的 4 元 kind，`mix` 的代数性质（§3.1）真的成立。
- 缺点：所有 `value_phase` 的 `None` 分支要改成 `Some(con("const"))`，
  且 `place`/`nested`/`mix` 都要处理它。

### 为什么这重要

演算 §3.1 的命题（`const` 是单位元、`(Phase, mix)` 是交换半群）在表示 A 下
**都没有对象**——`const` 不存在，所以谈不上是不是单位元。

论文不能写一个不存在的居民的性质。所以：

> **若要保留演算 §3 的定理，必须采用表示 B。**

### 实施步骤（低风险）

1. `value_phase` 的 `_ => None` 改成 `_ => Some(con("const"))`
2. `mix` 已经有 `(Const, p) | (p, Const) => Ok(p)`（`rules.rs:98`），
   所以代数部分不用改
3. `place` 里凡是对 `None` 的特判，改成对 `con("const")` 的特判
4. 跑全量测试，确认无行为变化

第 4 步是关键——如果测试全绿，说明这只是表示变更，不是语义变更。

---

## 10. 尝试与回退：`expr` 的 kind 强制

### 尝试

给 `expr` 的两个可见参数加 kind 检查：

```rust
let r = self.conv_with_kind(&args[0], phase, names, Kind::Row)?;
let a = self.conv_with_kind(&args[1], phase, names, Kind::Type)?;
```

期望：`expr ?r (list int)` 这类「值位置放了 row」的写法被拒绝。

### 结果：**回归，已回退**

两个失败，都说明 `conv_with_kind` 不是 `conv` 的严格版本：

1. **`??r` 丢失了 poly 语义。** `conv_with_kind` 没有处理 `TypeExpr::App { poly }`
   的分支（只有 `conv` 有），所以 `??r` 走 `rigid_with_kind`，从
   `Ty::Poly` 降级成普通 rigid row。测试
   `a_polymorphic_row_parameter_is_fresh_at_each_use` 抓到了。

2. **裸类型变量重新被接受。** `rigid_with_kind` 接受任意名字，因此
   `expr r int`（旧式，没有 `?` sigil）从**拒绝**变成**通过**。
   `docs/research/DESIGN-REVIEW.md:5` 那个「旧签名」示例突然能编译，
   `docs_are_true` 测试抓到了。

### 结论

`conv_with_kind` 只有在 `Kind::KeyMap` 时才等价于 `conv`；对其余 kind 它是
**更宽松**的路径，因为它绕过了 `conv` 的 `?` sigil 检查与 `poly` 处理。

**要加 kind 强制，必须先让 `conv_with_kind` 完整处理 `poly` 与 sigil 规则**，
否则：
- poly 静默降级（soundness 退化）
- 旧式裸变量复活（语言规则放松）

### 保留的部分

- `Kind::Phase` 变体（`ty.rs`）
- `kind_of` 对四个 phase 常量的分类（`reduce.rs`）
- FRAGMENTS 两处修正（原本就写错了，与本次无关）

这些是纯加法，854 测试通过。

### 后续：已按正确顺序完成（提交 `36e2d7f`）

第 1、2 步都做了，第 3 步待办：

1. ✅ `conv_with_kind` 现在与 `conv` 一样先处理 `??r`（建 `Ty::Poly` 并登记）、
   `?a`（`rigid_with_kind`）、再要求已知构造子。
2. ✅ `expr` 的两个可见参数按 kind 检查：row 位置 `Kind::Row`，值位置
   `Kind::Type`。`expr ?r (list int)` 现在被拒绝，而不是落成坏 SQL。
3. ⬜ `expr` 的 phase 显式化。

第 1 步顺带发现一处遗漏：测试 `aggregate_nullability_is_explicit` 写的是
`expr ?r (maybe a)`——裸 `a`。`conv` 早就拒绝裸名（注释说 "type names are
closed"，因为曾经的"单小写字母即变量"规则让 `amount = decimal` 与拼写错误
都变成隐式变量），而 `maybe` 的参数是最后一个还能漏过裸名的位置。

**教训**：`conv` 与 `conv_with_kind` 是两套并行实现，第二套只覆盖了 `KeyMap`
一种 kind。任何「在第二套上加检查」的改动，都会因为它的缺口而放松别处——
所以补缺口必须**先于**加检查。

---

## 11. 更正：`expr` 的 phase **已经是**方案 C

审计 §2 说「`expr ?r a` 在内部变成 `expr g ?r a`，`g` 由上下文继承」。
这一轮的实测表明这个说法**错了一半**。

### 实际规则（`infer.rs:820-843`，实测确认）

phase 不是由调用点决定的，而是**由签名自身的形状决定**：

```rust
let phase = match res {
    // 返回类型是 `agg (...)` 或 `win (...)` → 内部的 expr 是 row phase
    TypeExpr::App { head, .. } if head == "agg" || head == "win" => con("row"),
    _ => match wrapped.as_slice() {
        []          => self.fresh(),          // ← 裸 `expr` → 多态变量
        ["agg"]     => con("agg"),            // ← 参数里有 `agg (...)` 
        ["win"]     => con("win"),
        _ => return Err(clash(Agg, Win)),
    },
};
```

`wrapped` 是扫描签名参数收集到的 `agg`/`win` 包裹。

### 三条实测

| 签名 | phase | 行为 |
|---|---|---|
| `expr ?r int -> expr ?r int` | **fresh 变量** | row 与 agg 位置**都能用** |
| `agg (expr ?r int) -> ...` | `agg` | 只能 agg；用在 row 报「aggregates cannot mix」 |
| 同时有 `agg` 和 `win` 参数 | — | 报错（`mix` 的 `Agg ⊔ Win` 无定义） |

### 为什么这是方案 C

`expr ?r int` 里的 phase 是 fresh 变量，然后 `generalize_with`（`infer.rs:1623`）
把它**量化进 scheme**，每个使用点实例化成新变量，由使用位置统一。

这正是 `∀ (g : Phase). expr g ?r int` 的 HM 实现形式——**多态变量的标准处理**。
`scheme_result_expr`（`ty.rs:610`）的注释也证实：

> A variable phase in a polymorphic signature: the call site's own phase is what
> matters and it is not knowable here

### 结论：不需要改语法

- 方案 A（surface 写全 `expr row ?r`）没必要：phase 变量已经能表达多态
- 方案 B（外层构造子）已经在用：`agg (expr ?r ...)` 就是这个形状，且它**决定**了 phase
- 方案 C **已经是现状**

**所以审计 §7 第 2 条「实现缺陷」的判断是错的**，应降级为「文档缺失」：
用户看不出 `agg (expr ...)` 这个形状会锁定 phase，但这只是缺少说明，
不是类型系统不自洽。

### 真正剩下的问题

1. `scheme_result_expr` 对「变量 phase」一律报 `Phase::Row`（`ty.rs:620`），
   注释说「report row phase, which is the one every context accepts」。
   这是一个**近似**：调用者若需要 agg 就无法从 scheme 读出来。
2. 用户无法**显式**要求某个 phase（如「这个 helper 只接受 agg 参数」），
   只能通过 `agg (expr ...)` 这个间接形状。
3. `expr agg ?r` 在语法上不存在（`expr` 只收 2 个类型参数），
   所以 §8.1 的三种方案里，A 和 C 的**语法形式**都不存在。

**若论文要写显式 phase，需要新增语法**；但那不是修 bug，是加特性。

---

## 12. 约束求解的形式结构（对应 `solve`/`step`）

审计 §5 说这是「最可发表的部分」。这一节把实现的循环写成可论证的形式。

### 12.1 求解循环（`infer.rs:3768`）

```rust
loop {
    let mut progress = false;
    let mut keep = Vec::new();
    for (c, sp) in take(&mut self.pending) {
        match self.step(&c, sp) {
            Ok(true)  => progress = true,      // 已解决，丢弃
            Ok(false) => keep.push((c, sp)),   // 未就绪，保留
            Err(msg)  => return Err(...),      // 失败
        }
    }
    keep.append(&mut self.pending);   // step 可能产生新约束
    self.pending = keep;
    if !progress { return Ok(()) }    // 不动点
}
```

形式化：

```
C₀ = 初始约束集
C_{n+1} = { c ∈ C_n | step(c) = Wait } ∪ { 新约束 | step(c) = Solved }
终止条件：C_{n+1} = C_n
```

**关键性质**：`progress = false` 意味着本轮没有任何约束被解决。若此时 `C ≠ ∅`，
求解**成功返回**（留下未解的约束给后续阶段），而不是报错——这是延迟约束
的核心：`Cons::Overload` 可能需要更多信息，等不到就留给调用者。

### 12.2 `step` 的三值结果

| 结果 | 含义 | 对约束集 |
|---|---|---|
| `Ok(true)` | 解决 | 移除 |
| `Ok(false)` | 未就绪 | 保留 |
| `Err` | 失败 | 整体失败 |

13 个 `step_*`（`infer.rs:3813-3826`）实现这三值之一。

### 12.3 终止性论证的条件

**命题**：若每个 `step` 满足以下两条，则求解终止。

1. **有限性**：`step` 产生的约束不超过签名中可出现的行/字段数的某个函数。
2. **单调性**：`step` 只作用在已经「更确定」的项上——即它不会把一个约束
   变成结构更大的同类约束。

**这两条不能由代码直接读出来**，需要逐个 `step_*` 验证。这是论文必须做的工作，
也是我不知道它是否成立的地方——**若某条不成立，求解可能不终止**。

审计未测此点。这是下一轮应当测量的：

> 构造一个能触发「约束反复生成同类约束」的程序，看求解是否循环。

已知的可疑点：`step_overload` 解决一个 overload 时会 push 候选的约束
（`solve` 的注释说 "Resolving an overload may have added the candidate's
constraints"）。若候选的约束又产生 overload，理论上可能循环——实际
是否被签名大小或候选有限性挡住，需要测量。

### 12.4 论文可以主张什么

**现在能主张的**：

- 求解是**不动点迭代**，且每次迭代要么解决至少一个约束，要么终止。
- 该结构是**标准的**：它等价于 constraint handling rules 的一个实例。

**尚不能主张的**：

- 终止性（需要 §12.3 的两条）
- 完备性（是否存在该解而求不出的约束）
- 与 HM 主类型的关系（延迟约束破坏了「最一般类型」的唯一性吗）

这三条是论文的**开放问题**，应如实列出而不是回避。

### 12.5 终止性：实测证据（本轮）

构造 `n` 层嵌套的 `+`（每层产生一个 `Cons::Overload`），测求解耗时：

| 层数 | 耗时 |
|---|---|
| 10 | 21 ms |
| 20 | 31 ms |
| 40 | 69 ms |
| 60 | 132 ms |

**线性增长**：6 倍输入 → 6.3 倍时间。没有出现约束反复生成的迹象。

100 层无法测试，但不是求解器的问题——解析器先拒绝：
`this operator chain is more than 128 links long`。

**结论**：在可测范围（≤60 个 overload，受解析器 128 链长限制）内，
求解耗时对约束数线性，这**支持** §12.3 的有限性假设，但**不构成证明**：

- 只测了 `Cons::Overload` 一种约束
- 只测了链状结构，未测 `Merge`/`MapValue` 的嵌套
- 线性 ≠ 终止（虽然线性增长强烈暗示有测度）

**论文应写**：给出测度（候选集大小之和 + 待解约束数），并证明每个
`step_*` 使测度严格下降或保持不变且不生成同类约束。实测数据作为佐证。

---

## 13. `??r` 的形式语义（分歧清单第 5 条）

### 13.1 它解决的问题

一个 helper 的参数若是 `expr ?r string`，那 `?r` 是**一个**行：它的所有使用
共享同一行。当这个参数被喂进 join 两侧时，两侧的行不同，统一就失败。

`??r` 说「每次使用实例化自己的行」，于是同一个参数可以在不同的行上使用。

**实测**（`crates/cagara-hir/src/check/tests.rs:4712` 的形状）：

```cagara-fragment
q = (p : expr ??r string) =>
  (x & where (.pt_dt == p))
  & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)
```

| 标注 | 结果 |
|---|---|
| `??r` | 通过：`p` 在 `x` 的行和 `y` 的行上各读一次 |
| `?r` | 失败：一个行不能同时是 `x` 的行和 `y` 的行 |

### 13.2 实现方式（`ty.rs:15-27`、`infer.rs:1492`）

```rust
Ty::Poly(u32, String)   // ??r
```

- **永不统一**（`unify` 里没有它的规则）
- 每个使用点由 `freshen_poly` 换成 `fresh_with(false, true, Kind::Row)` 的新变量
- 同一注解里同名 = 同一变量（`names` 用 `"??r"` 前缀隔离命名空间）

### 13.3 与标准 row-polymorphism 的对应

标准做法是 ∀-elimination：

```
∀r. τ  ⟹  τ[r := ρ]  （ρ 是任意的，每次实例化独立）
```

`??r` 实现的是它的 HM 变体：

```
??r  ⟹  fresh 变量 ρ_i  （第 i 次使用）
```

**差别**：标准 ∀ 可以显式指定实例（`f @Row`）；`??r` 只能靠推断。

### 13.4 一个必须记录的限制：`??r` 不能出现在结果位置

实测：

```cagara-fragment
f : expr ??r int -> expr ?r int = x => x
-- error: expected ?r, found ??r
```

因为返回的 `x` 携带的是参数的 `??r`，而结果位置要 `?r`——**两者永不统一**。

**所以 `??r` 只用于参数**，而且返回类型不能再引用它。这是一条实现限制，
论文里应写成：

> `??r` 只在负位置（参数）有意义；若出现在正位置，它与任何类型都不统一。

### 13.5 与 §2 的关系

`??r`（行多态）和 `expr` 的 phase 多态（§11）是**两个独立的多态维度**：

| | 机制 | 量化位置 |
|---|---|---|
| row | `Ty::Poly` + `freshen_poly` | 参数 |
| phase | fresh 变量 + `generalize_with` | 任意 |

phase 走标准 HM 量化（能被 `generalize_with` 收进 `gens`），
而 `??r` 不走——它是「在 annotation 里写的、使用点刷新的标记」。
**这是两套机制，论文需要分别描述。**

---

## 14. 重载选择：现状、能否形式化、替代方案

### 14.1 现状的三层结构（`overload.rs:85-260`）

**第一层 `fitting`**：试统一，能统一的留下。这是**精确**的——`fits` 做
trial unify 再回滚，没有启发式。

**第二层 `prefer`**：多于一个候选时打分，最高者胜。

**第三层（关键）**：`winners.len() == 1` **还不够**。还要
`ranked_on_resolved_arguments` 为真——即**参与比较的参数类型全部已解析**。
否则整个决策**推迟**，把约束留到仲裁阶段（`arbitrate_pending`）。

### 14.2 评分表（完整导出）

`param_score(cand, arg)`：

| 候选参数 | 实参 | 分 |
|---|---|---|
| `expr ?r T` | `expr ?r T'` | `4 + value_score(T, T')` |
| `expr ?r _` | `Var` | 1 |
| `maybe _` | `Var` | −1 |
| `expr ?r _` | `Con _` | −4 |
| `expr ?r _` | 其它 | −3 |
| `Con _` | `expr ?r _` | −2 |
| `Con _` | `Var` | 0 |
| 其它 | | 0 |

`value_score(cand, arg)`（比较 `expr` 内部的值类型）：

| cand maybe | arg maybe | cand var | arg var | 分 |
|---|---|---|---|---|
| – | – | 真 | 真 | 1 |
| – | 真 | 真 | – | 0 |
| – | 假 | 真 | – | 2 |
| 真 | – | 假 | 真 | −1 |
| 假 | – | 假 | 真 | 3 |
| c == a | | | | 3 |
| 其它 | | | | −3 |

### 14.3 这套评分**不是**随意启发式

我原先的判断（审计 §10）过重了。三条证据：

1. **只在类型已解析时生效**（§14.1 第三层）。未解析时推迟，不猜测。
2. **分数相等就是歧义**（`winners.len() > 1` → `ambiguous use`），从不
   因为"声明顺序"而静默取一个。
3. 每一条的目的都能读出：`expr` 参数配 `expr` 实参（+4）——行表达式要
   行索引参数；`maybe` 候选配未知实参（−1）——语言默认非空。

**所以它是「在信息不足时保持中立、在信息充分时偏向语法默认值」的启发式，
而不是一个无原则的打分器。**

### 14.4 能否换成声明式偏序？

**候选方案**：定义具体性偏序

```
expr ?r T   ≺  expr ?r (maybe T)        非空更具体
Con T        ≺  expr ?r T                值更具体于表达式
expr ?r T    ≺  expr ?r T'   若 T ≺ T'
```

规则：若恰有一个候选严格最具体，选它；否则歧义。

**与现状的等价性分析**：

| 情形 | 现状 | 偏序方案 | 一致？ |
|---|---|---|---|
| `expr` vs `Con` 候选，实参是 `expr` | `expr` 胜（4 vs −4） | `Con ≺ expr`，故 `expr` 胜 | ✅ |
| `expr` vs `Con` 候选，实参是字面量 | `Con` 胜（0 vs −3） | 同 | ✅ |
| `maybe T` vs `T` 候选，实参已解析为 `maybe` | `maybe` 胜（3 vs −3） | `T ≺ maybe T`，故 `maybe` 胜 | ✅ |
| `maybe T` vs `T` 候选，实参未解析 | **推迟** | 偏序也无法定 | ✅ 都是推迟 |
| 两个候选不可比较 | 分数可能相等 → 歧义 | 歧义 | ✅ |

**结论：在已解析的情形下，分数排序与偏序一致。** 因为分数表的每条都是
「更具体的候选得更高分」的量化形式，而分数的**绝对差值**（4/−4、3/−3）
不影响胜负，只影响与第三种候选的比较——而那些比较也保序。

**关于传递性——我原先的担心是错的。** 对**固定实参**，`match_score` 给每个
候选算出一个**标量**（各位置的分数相加），而标量与标量的比较必然传递。
多参数求和不会引入非传递：`A = (expr, Con)` 与 `B = (Con, expr)` 对
`(expr, expr)` 各得 `4 + (−2) = 2` 与 `(−2) + 4 = 2`，**相等**，
于是判为歧义而不是静默选一个。

所以评分与偏序在**已解析**的情形下给出同样的胜负，区别只在于：
偏序能解释*为什么*（更具体），分数只给出数值。

**结论：不需要用偏序替换评分。** 需要的是**记录**每条分数背后的直觉，
这已经在 §14.3 做了。真正缺的是「已解析」判据的精确化（§14.5）。

### 14.5 论文该写什么

**可以主张**：
- `fitting` 是精确的（trial unification）
- 歧义有明确定义（分数相等 → 报错，不是静默选择）
- 未解析时推迟，不猜测

**应当承认**：
- 评分是**整数加法**，可能非传递；偏序版本更严谨但未实测等价
- "已解析"的定义（`any_resolved_argument`）是近似——它检查值类型是否
  为变量，不是真正的信息充分性判据

**开放问题（第 6 轮实测后的修订）**：

- **不需要**换成偏序：传递性成立（§14.4），且评分的每条都能解释。
- 「已解析」判据的精确化仍然是真问题：`any_resolved_argument`
  （`overload.rs:187`）检查 `expr` 值类型是否为 `Var`，但"信息充分"的
  正确判据应是"统一后的约束集是否已把候选区分开"。
- 实测未发现因此产生的错误接受：`coalesce 0 .a`（值已解析）决定正确，
  嵌套 `coalesce 0 (coalesce 0 .a)` 的拒绝来自内层返回 `int` 而非
  `maybe`，是类型正确的行为，与该判据无关。

---

## 15. `coerce` 的完整规则（更正审计的「4 条」）

审计 §4 说有四条隐式转换。**实际有 11 条**（`infer.rs:2705`，逐条读完）。
低估的原因是我当时只 grep 了 `Ty::Con` 开头的那几条，漏了 `Row`/`Empty`/`list`
与末尾的兜底分支。

### 15.1 完整列表

记号：`a` 是实参类型，`e` 是期望类型，都是 `resolve` 后的。

| # | 规则 | 前提 | 作用 |
|---|---|---|---|
| 1 | `Row r ⟹ record_expr` | `record_expr` 有 4 槽 | 把 `a` 统一到字段槽 `ea[2]` |
| 2 | `record_expr ⟹ expr` | 各 4/3 槽 | 相位、行、输出行分别统一 |
| 3 | 标量 `s` ⟹ `expr` | `s ∈ SCALARS`，无参数 | `lift(s, ea[2])` |
| 4 | 标量 `s` ⟹ 标量 `e` | `s ∈ SCALARS`，无参数 | `lift(s, e)` |
| 5 | `list x` ⟹ `expr` | `ea.len()==3` | 统一 `ea[2]` 与 `list x` |
| 6 | `expr` ⟹ 标量 | **行自由**且目标是标量 | 统一值槽与目标 |
| 7 | `expr (maybe bool)` ⟹ `expr bool` | 期望侧行是 `join` | 只统一相位与行，**不改值** |
| 8 | `expr` ⟹ `sortkey` | — | 报错：排序键必须说方向 |
| 9 | `Row` ⟹ `winspec` | — | 转 `winspec` |
| 10 | `list x` ⟹ `list y` | — | 递归 `coerce(x, y)` |
| 11 | 兜底 | — | 先查 nullability 冲突，再 `unify` |

### 15.2 每条写成 subsumption 规则

```
──────────────────────────────────── (1) RowToRecord
Γ ⊢ r : Row     record_expr g r' fields out
Γ ⊢ r : record_expr  ⟹  r' = r

──────────────────────────────────── (2) RecordToExpr
Γ ⊢ x : record_expr g r fields out
Γ ⊢ x : expr g r out

──────────────────────────────────── (3) ScalarToExpr
s ∈ SCALARS
Γ ⊢ v : s   ⟹   Γ ⊢ v : expr g r s

──────────────────────────────────── (4) ScalarToScalar
s ∈ SCALARS    Γ ⊢ v : s
Γ ⊢ v : t   ⟹   s ≤ t（由 lift 定义）

──────────────────────────────────── (5) ListToExpr
Γ ⊢ xs : list a
Γ ⊢ xs : expr g r (list a)

──────────────────────────────────── (6) RowFreeExprToScalar
Γ ⊢ e : expr g r a    r 是自由变量（不读行）
Γ ⊢ e : a            （丢弃 expr 包装）

──────────────────────────────────── (7) JoinPredicateNullable
Γ ⊢ p : expr row r (maybe bool)     r = join r₁ r₂
Γ ⊢ p : expr row r bool             （值不变，见 15.3）

──────────────────────────────────── (10) ListMap
Γ ⊢ xs : list a    a ⟹ b
Γ ⊢ xs : list b
```

规则 8/9 是阶段约束的入口，不是通常意义上的 subsumption。

### 15.3 唯一的「不 sound」嫌疑：规则 6

规则 6 说：**行自由的 `expr` 可以当它内部的值用**。

```
Γ ⊢ e : expr g r a     r 自由
────────────────────────────
Γ ⊢ e : a
```

**这不是标准 subsumption** ——它丢弃了 `expr` 包装，也就是丢弃了"这是一个
表达式"这个事实。为什么成立？因为 `r` 自由意味着这个表达式**不读任何行**，
所以它退化成常量，`expr g r a` 与 `a` 在语义上等价。

**实测**（`infer.rs:2755` 的注释也这么说）：

```cagara-fragment
-- `year currentDate` 的类型是 `expr ?r int`，r 未被约束
n : expr ?r int = year currentDate
```

**论文必须论证**：`r` 自由的判定（`is_row_free`）是保守的——它只在 `r` 是
未绑定变量时触发，所以不会把真正读行的表达式错判为常量。

### 15.4 规则 7 是「有意的类型系统让步」

```
Γ ⊢ p : expr row (join r₁ r₂) (maybe bool)
────────────────────────────────────────────
Γ ⊢ p : expr row (join r₁ r₂) bool
```

**值不变，只放宽类型**。理由（代码注释）：SQL 的 join 语义已经说
`NULL = anything` 永不为真，所以让 `maybe bool` 通过是**语义正确**的。
若不放宽，三表 left join 的第二个 key 变 nullable 后就无法写。

替代方案 `?? 0` 会生成 `COALESCE(key, 0)`，把 NULL 扩展行匹配到真 key=0 的行
——**错误的语义**。所以规则 7 比 `coalesce` 更正确。

**这是论文里值得单列的一节**：它不是 soundness 的漏洞，而是
「SQL 的三值逻辑与类型系统的二值假设之间」的必要桥。

### 15.5 `decimal` 不在 `SCALARS` 里 —— 真实缺口

`SCALARS = ["int","float","string","bool","date","timestamp"]`
（`reduce.rs:215`），**不含 `decimal`**。

后果：`decimal p s` 不能通过规则 3/4 提升或转换，只能走兜底的 `unify`。
而 `lift` 里又有 `("int","decimal") => Ok(())`（`infer.rs:2838`），
说明整数字面量**可以**当 decimal 用。

实测（`cagara 0.5.1`）：

```cagara-fragment
q  : expr ?r (decimal 18 2) = 1      -- 通过（走 lift 的 int→decimal）
q2 : expr ?r (decimal 18 2) = 1.5    -- 失败
q3 : expr ?r (decimal 18 2) = "1.5"  -- 失败
```

以及：

```cagara-fragment
t : query { f = float, d = decimal 18 2 } = table "s" "t"
r : expr ?r (decimal 18 2) = f-column   -- 失败
```

### 15.6 这个缺口的准确形状

`lift`（`infer.rs:2812`）的注释明确说：

> `decimal` belongs with `float`: an int is *exactly* representable as a
> decimal, so accepting `2` where `decimal 18 2` is expected is the same
> concession as accepting it where `float` is

但实现只有：

```rust
matches!((s, t), ("int", "float" | "decimal") | ("string", "date" | "timestamp"))
```

**`float → decimal` 缺失，`float` 字面量也到不了 `decimal`。**

这不是「设计上不允许」，而是**注释描述的行为没有完整实现**。三条路径的现状：

| 从 | 到 `decimal` | 到 `float` |
|---|---|---|
| `int` 字面量 | ✅ | ✅ |
| `float` 字面量 | ❌ | ✅（自反） |
| `float` 列 | ❌ | ✅ |

**这是审计清单里第一个既真实又局部的不一致。**

### 15.7 这是**设计一致**，只是注释措辞不准

进一步检查后，这个缺口不是缺陷：

**`toDecimal` 明确支持 `float`**（`std.cagara:366`）：

```cagara-fragment
toDecimal : expr ?r int -> expr ?r int -> expr ?r float -> expr ?r (decimal ?p ?s)
```

实测：

```cagara-fragment
q : expr ?r (decimal 18 2) = 1.5                    -- 失败
q : expr ?r (decimal 18 2) = toDecimal 18 2 1.5     -- 通过
```

所以 `float → decimal` 是**允许的，但必须显式**。这是正确的设计：

| 转换 | 隐式 (`lift`) | 显式 (`toDecimal`) | 理由 |
|---|---|---|---|
| `int → decimal` | ✅ | ✅ | 整数**精确**可表示为小数 |
| `float → decimal` | ❌ | ✅ | 浮点转小数**可能丢精度** |

`lift` 是**字面量**的隐式提升（`infer.rs:2812`，三个调用点都只处理字面量），
它只容忍精确的转换。要求 `float` 写 `toDecimal` 强迫作者面对精度。

### 15.8 唯一要改的是注释

`lift` 的注释说：

> `decimal` belongs with `float`: an int is *exactly* representable as a decimal,
> so accepting `2` where `decimal 18 2` is expected is the same concession as
> accepting it where `float` is

**这句话本身没说完**：它解释了为什么 `int → decimal` 可以，但没有说明
`float → decimal` 为什么不可以。读代码的人会以为漏了。

**正确表述**：

> `int` widens to `float` and to `decimal` because an integer is exactly
> representable in both. `float` does **not** widen to `decimal`: a binary float
> is not exactly representable in a base-10 type with fixed scale, so that
> conversion is `toDecimal`, where the author states the precision and scale.

这是本轮唯一值得动的实现改动——**改注释，不改行为**。

---

## 16. 求解器终止性：完整证明

§12.3 说终止性是开放问题。本轮读完全部 13 个 `step_*` 后，**它成立**。

### 16.1 关键事实：`step_*` 不生成约束

逐函数检查（脚本枚举全部 `step_*` 的函数体）：

```
没有任何 step_* 生成约束或递归调用 solve
```

13 个 `step_*` 里 **`pending.push` 出现 0 次，`self.solve()` 出现 0 次**。

所有约束生成发生在**推断期**，不在求解期：

| 生成点 | 位置 | 阶段 |
|---|---|---|
| `overload_type` | `overload.rs:395` | 推断 |
| `prim_type` 及其内部 | `infer.rs:3385-3670` | 推断 |
| `cons` 生成 | `infer.rs:1506/1728/1792/2954` | 推断 |

### 16.2 证明

**命题**：`solve()` 的 `loop` 每次迭代要么减少 `pending` 的大小，要么终止。

**证明**：设第 n 轮开始时有 `k` 个约束。

1. 每次 `step(c)` 的三种结果：
   - `Ok(true)`：`c` 被丢弃 → `k` 减 1
   - `Ok(false)`：`c` 被保留 → `k` 不变
   - `Err`：直接返回，终止
2. 由 §16.1，`step` **不生成新约束**，所以本轮结束时
   `|pending| ≤ k`，且等于 `k` 当且仅当**每个**约束都返回 `Ok(false)`。
3. `progress` 在任一 `Ok(true)` 时被置真。若 `progress == false`，则所有
   约束都是 `Ok(false)`，循环在下一行 `return Ok(())` 终止。
4. 若 `progress == true`，则至少一个约束被解决，`|pending|` 严格减 1。

所以每轮迭代**要么严格减少 `|pending|`，要么终止**。由于 `|pending|` 是
非负整数，循环最多迭代 `k₀ + 1` 次。∎

**测度**：`|pending|` 本身。

### 16.3 为什么这个证明比预期简单

我在 §12.3 假设需要「每个 `step` 使测度严格下降或保持不变且不生成同类约束」
这类复杂条件。实际上**只需要一条**：`step` 不生成约束。

这条性质不是偶然的——它来自架构：约束由推断期的 `prim_type`/`overload_type`
一次性生成完，求解器只做**消除**。求解器是纯粹的 *constraint solver*，
不是 *constraint propagation*。

**这是论文里值得强调的设计选择**：它让终止性成为一条引理而不是一个假设。

### 16.3.1 实测确认

在 `solve` 的 `keep.append(&mut self.pending)` 之前插桩，统计每轮推入的约束数，
跑移植的 `corp_account.cagara`（含多个 overload）：

```
CAGARA_TRACE_SOLVE=1 cagara check src/corp_account.cagara | grep -c 'step pushed'
0
```

**一次也没有**。求解期的 `pending` 始终为空。

同时修正了 `solve` 上方那条误导性注释：

> Resolving an overload may have added the candidate's constraints.

这句话**不成立**——`step_overload` 只做 `unify` 与 `record`，不 push。
注释已改为陈述真实的不变量，并说明 `append` 保留是为了在将来某个
`step_*` 真的 push 时仍能排空，届时终止性论证必须重做。

### 16.4 一个诚实的边界

证明只覆盖 `solve()` 的循环。它**不**覆盖：

- **`check_def` 的递归**（前向引用会内联检查，`active` 栈检测循环）。
  那里的终止性来自「定义按顺序检查」+ 「循环被显式拒绝」。
- **`unify` 的递归深度限制**（`MAX_UNIFY_DEPTH = 512`）。超出即报错，
  所以也是终止的，但那是**拒绝**而不是收敛。
- **`normalize` 的预算**（`MAX_DEPTH`/`MAX_WORK`），同理。

这三处都是「显式限界 + 拒绝」，不是「证明了收敛」。论文应区分表述：
求解器是**收敛的**，其余三处是**有界拒绝的**。
