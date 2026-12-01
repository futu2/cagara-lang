# Cagara 类型系统规范

> 本文是**规范**，不是研究日志。它按逻辑顺序给出 Cagara 的类型系统定义。
>
> 那些按轮次记录发现的文档（`CORE-CALCULUS-V2.md`、`TYPE-SYSTEM-AUDIT.md`）
> 是它的**论证与证据**：每一条规则在那里都有实现出处、实测数据，
> 以及「为什么是这样而不是那样」的讨论。本文只陈述结论。
>
> 每节末尾的 `↳` 指向证据所在。

---

## 1. Kinds

```text
K ::= Type | Row | Phase | KeyMap | ValueMap | Nat
```

| Kind | 居民 | 用途 |
|---|---|---|
| `Type` | 标量、`maybe`、`list`、`expr`、`agg`、`win`、`query`、函数 | 值的类型 |
| `Row` | `⟨⟩`、`⟨l₁:T₁, …, lₙ:Tₙ \| r⟩`、行变量 | 列集合 |
| `Phase` | `const`、`row`、`agg`、`win` | 索引：值在哪个阶段可用 |
| `KeyMap` | `id`、`prefix "s"`、`suffix "s"`、`compose f g` | 类型级列改名 |
| `ValueMap` | `nullable`、`nonnull` | 类型级值包装 |
| `Nat` | `0`、`1`、`2`、… | `decimal` 的精度/标度 |

**判据**：`expr` 的三个参数分别要求 `Phase`、`Row`、`Type`。
`expr int r a` **不**良构。

**实测**：kind 违例给出专属错误，与普通类型不匹配可区分——

```cagara-fragment
q : expr ?r int = { a = 1 }
-- error: `q` does not match its signature: kind mismatch: cannot unify Row with Type
```

`kind mismatch` 这个措辞只在 kind 层失败时出现，说明检查实际生效。

↳ 证据：`CORE-CALCULUS-V2.md` §1；实现 `Kind::Phase` 在 `ty.rs:321`，
分类在 `reduce.rs` 的 `kind_of`。

---

## 2. Types

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s                  p, s ∈ Nat
       | maybe A
       | list A
       | expr g r A                   g : Phase, r : Row
       | agg A                        ≡ expr agg r A（语法别名）
       | win A                        ≡ expr win r A
       | query r                      r : Row
       | A -> B

r, s ::= ⟨⟩
       | ⟨l₁:T₁, …, lₙ:Tₙ | r⟩        r 是 Empty 或行变量
       | merge r s                    右胜覆盖
       | joinOverlay r s              连接输出：重名者右侧改名
       | mapValue w r                 w : ValueMap
       | removeKey k r                k : Sym
```

### 2.0 `expr` 的槽位是强制的

```text
expr :: Phase → Row → Type → Type
```

**三个槽，一个不少。** 没有「省略 phase 用两槽」的第二种形式。

**曾经存在第二种**：注释里说「`expr` carries three slots where the phase is
explicit and two where it is the row phase」，所以 `coerce` 规则 6 和
`is_row_free` 都按 `ea.len() == 3 || ea.len() == 2` 分支处理。

**实测该分支是死代码**：把 `is_row_free` 的两槽路径改成 `panic!`，跑全量
854 测试——**一次也不触发**。构造函数 `expr(p, r, a)` 始终产生 3 槽，
没有任何地方手工造 2 槽。

已删除两槽路径，`is_row_free` 现在 `debug_assert!(ea.len() == 3)`。

### 2.1 唯一表示

**`agg` 和 `win` 不是独立类型。** 一个聚合表达式就是 `expr agg r a`；
没有第二种写法。

**必须区分两个不同的东西**：

| 形式 | 含义 | 是类型吗 |
|---|---|---|
| `expr(con("agg"), r, a)` | 一个聚合表达式 | ✅ 唯一的表示 |
| `con("agg")` = `Con("agg", [])` | **phase 值本身**（`expr` 的第一槽） | ❌ 是索引，不是类型 |
| `Con("agg", [inner])` | 旧形式：整个聚合表达式 | ❌ **已消除** |

前两者容易混淆，因为都叫 `agg`。第三者是历史遗留，见 §2.2。

### 2.2 消除旧形式的记录

在此之前实现有**两套**表示并存：

| 来源 | 内部形式 |
|---|---|
| 用户写 `agg (expr ?r ?a)` | `expr(agg, r, a)` — 经 `conv`（`infer.rs:1126`） |
| `prim_type` 里的 `filtered`/`distinctAgg`/`over` | `Con("agg", [expr(row,r,a)])` — 旧形式（`infer.rs:3634`） |

同一个概念，两条路径产生两个类型。下游每个读取点都得写两个分支：

```rust
// value_phase 的旧代码
Ty::Con("expr", ea) => ea[0].clone(),   // 新
Ty::Con("agg", _) => con("agg"),        // 旧
Ty::Con("win", _) => con("win"),        // 旧
```

**已统一**：`infer.rs:3634` 改为构造 `expr(con("agg"), r, a)`。
全量 854 测试通过，行为无变化。

**验证旧分支确为死代码**：把 `value_phase` 的旧分支改成 `panic!`，
跑全量 854 测试——**一次也没触发**。这证明旧形式在运行时不再出现。

**但 `scheme_result_expr` 的 `Con("agg", _)` 分支保留**：实测证明它命中的是
`Con("agg", [])`（零参数），那是 phase 值，不是旧形式。两者在模式匹配上
无法区分（都是 `Con("agg", _)`），所以该分支必须保留并注释清楚。

↳ 证据：§2、§11；实现 `conv` 在 `infer.rs:1083-1130`、`prim_type` 在
`infer.rs:3634`。

### 2.3 行操作：一个中性项，不是每种操作一个变体

行是**映射**。行上的函数是封闭的，且只有四个：

| 函数 | 语义 | 重名时 |
|---|---|---|
| `merge r s` | 并集，右侧覆盖；只在右侧出现的列追加在末尾 | 左侧那列**消失** |
| `joinOverlay r s` | 并集，两侧都留；冲突者右侧改名 `right_<l>` | 两列**都在** |
| `mapValue w r` | 每个字段类型套上 `w` 指定的包装 | — |
| `removeKey k r` | 去掉列 `k` | — |

**只有 `joinOverlay` 是连接的输出。** 两者**都不是**交换的：

```text
merge {id=int} {id=string}  = {id=string}     -- 右侧胜
merge {id=string} {id=int}  = {id=int}        -- 顺序改变结果

joinOverlay {id,v} {id,v}   = {id, right_id, v, right_v}   -- 冲突集由左侧决定
```

这**不是**可以互换的两种风格，是两个不同的函数：`update` 要的是覆盖，`join`
要的是不丢列。用 `merge` 写 `join` 的签名，重名列会在用户不知情时丢失。

`removeKey` 的两条式子才真的是顺序无关的（实测）：
`removeKey k (removeKey j r) = removeKey j (removeKey k r)`（`k ≠ j` 时）。

**中性项（neutral term）只有一种形状**：

```text
Neutral ::= stuck(op, [operand…])        op ∈ {merge, joinOverlay, mapValue, removeKey}
```

即「函数名 + 操作数」。当操作数不足以计算时，项保持这个形状；一旦操作数
已知，它归约为行。**不**是每种操作一个 `Ty` 变体。

**为什么这个区别重要**（实测教训）：曾有三种变体并存
（`Ty::Merge`、`Ty::MapValue`、`Ty::RemoveKey`），每个读取点都要写三遍分支。
这导致 `zonk` 只重新归约了 `merge`，另外两个**永不归约**——一个延迟的包装

```cagara-fragment
mv = w => q => q & mapValue w
a = users & mv "nullable"
```

类型检查正确，但**打印**成 `query (mapValue "nullable" {…})`，而不是它计算出
的行。根因是同一组操作有两份手写分派表。现在只有一份 `apply_row_op`，
`whnf` 和 `zonk` 都调用它。

**构造子即归约**。每个操作有一个智能构造器（`merge_rows`、`join_overlay`、
`map_value`、`remove_key`）：能算就直接算，不能算才返回中性项。因此不存在
「本该归约却留着」的中间状态。

**归约入口**：

| 函数 | 何时调用 | 作用 |
|---|---|---|
| `apply_row_op(op, args)` | `whnf`、`zonk` | 重新应用一次，能算则算 |
| `whnf` | `coerce`、`unify` | 比较前求弱头范式 |
| `zonk` | 打印、`--types`、阶段检查 | 记录/显示前替换并归约 |

**不可归约的两种情况**（`ty_fields` 在封闭层面读中性项时按此处理）：

- 操作数仍是变量 → 等待
- 操作数**永远**不会确定（缺列 / 未知包装）→ 由拥有该操作的阶段报错
  （`step_omit`、`step_map_value`），比较层面当作「不知道」而不是「失败」

↳ 证据：`CORE-CALCULUS-V2.md` §5；实现 `ty.rs` 的 `RowOp`/`apply_row_op`、
`unify.rs` 的 `whnf`/`zonk`、`row.rs` 的 `Row::of_ty`。

---

## 3. Phase 代数

`mix` 是**部分**函数。下面的表是**运算式**的写法，由命题 3.3 的偏序
最小上界推出，不是另一条独立的规则：

```text
mix const p  = p          mix p const  = p
mix row row  = row        mix agg agg  = agg
mix win win  = win        mix row win  = win        mix win row = win
（其余无定义：row⊔agg、agg⊔win）
```

**命题 3.1**：`(Phase, mix)` 是交换的、结合的（在定义处），`const` 是单位元。

**命题 3.2**：定义部分的偏序 `≤` 是

```
          win
           │
          row        agg
           ╲        ╱
           const
```

即 `const ≤ row ≤ win`、`const ≤ agg`。`agg` 与 `row`、`win` 不可比较。

**命题 3.3**：`mix` 恰是 `≤` 的**部分最小上界**：
`mix p q = p ⊔ q`（有定义时）。

**推论**：`(Phase, mix)` **不是** join-semilattice。但这不是「带两个无定义
join 的交换半群」这么弱——`join` 存在与否完全由 `≤` 决定：

```
p ⊔ q 存在  ⟺  ∃r. p ≤ r ∧ q ≤ r
```

**没有唯一极大元**。`agg` 和 `win` 都是极大的。这正是两处无定义的由来：
聚合和窗口不是「同一件事的两种程度」，而是两个不可比的东西。

**语义解释**：

> 聚合消费整个组，行表达式读单行。一个表达式不能同时读「这一行」和「整组」。
> 窗口在**已经存在**的行分区上计算，所以不能在「将会产生这些行的聚合」还在
> 计算时读取它。

**`row ≤ win` 值得单说**：窗口的排序键和分区键**就是**行表达式，所以 `row`
位置上能用的一切，在窗口里都能用。

### 3.1 一次定义，三处引用

`place`、`mix`、`nested` 曾是三张各自写就的表，描述同一组四点。现在只有
一个关系 `Phase::is_below`，三者都从它推出：

| 规则 | 定义 | 实现 |
|---|---|---|
| `place(位置, p)` | `p ≤ cap(位置)` | `rules::place` |
| `mix p q` | `p ⊔ q` | `rules::mix` |
| `nested p` | `p ≤ row` | `rules::nested` |

`cap` 是位置接受的最高相位：

| 位置 | `cap` |
|---|---|
| `where` | `row` |
| 排序键 / 分区键 | `row` |
| join 谓词 | `row` |
| `select` | `win` |
| `agg` | `agg` |

`where`、排序键、join 谓词有**相同的** `cap`，但它们是不同的位置——错误消息
不同，因为只有 `where` 能指向「改用 `agg` 阶段」这个修法。

**错误消息不由偏序推出**。偏序只决定**是不是**错误；消息由位置的语义决定，
因为每个位置有不同的修法。「相位太高」不是修法。

两处无定义对应不同消息：

| 无定义 | 消息 |
|---|---|
| `row ⊔ agg` | "aggregates cannot mix with ungrouped columns" |
| `agg ⊔ win` | "use `agg` first, then `select` the window" |

↳ 证据：§3；实测 16 格：非对称 0、非结合 0；四条用例见 §3.3。
重写前后逐字对比错误消息：一致（见 `13143b3` 的提交说明）。

---

## 4. 表达式

```text
Γ, (r.l : A) ⊢ e : expr g r A
────────────────────────────── (Field)
Γ ⊢ .l : expr g r A


Γ ⊢ e₁ : expr g r A    Γ ⊢ e₂ : expr g r A    A 有 Num
────────────────────────────────────────────────────── (Arith)
Γ ⊢ e₁ + e₂ : expr g r A


Γ ⊢ p : expr g r bool   Γ ⊢ a : expr g r A   Γ ⊢ b : expr g r A
─────────────────────────────────────────────────────────────── (If)
Γ ⊢ if p then a else b : expr g r A


Γ ⊢ e : expr row r A
───────────────────── (Agg)
Γ ⊢ agg e : expr agg r A
```

### 4.1 phase 多态

一个签名里裸写 `expr ?r A` 时，`g` 是**被量化的变量**：

```text
Γ ⊢ e : ∀g. expr g r A   ⟹   每次使用实例化独立的 gᵢ
```

**规则（shape-driven）**：`g` 由签名自身的形状决定：

| 签名的参数/返回形状 | `g` |
|---|---|
| 裸 `expr ?r A` | fresh 变量（多态） |
| 参数中有 `agg (expr ?r A)` | `agg` |
| 参数中有 `win (expr ?r A)` | `win` |
| 同时有两者 | 报错（§3 的无定义） |

**实测**：

```
expr ?r int -> expr ?r int        → row 位置 ✅   agg 位置 ✅
agg (expr ?r int) -> ...          → row 位置 ❌   agg 位置 ✅
```

这是 `∀g. expr g ?r A` 的 HM 形式——**phase 多态已经存在，无需新语法**。

↳ 证据：§11；实现 `infer.rs:820-843`。

### 4.2 行多态：`??r`

`??r` 与 `?r` 是**两个不同的机制**：

| 写法 | 类型 | 行为 |
|---|---|---|
| `?r` | `Var`/`Rigid` | 一个行，所有使用共享 |
| `??r` | `Ty::Poly` | **永不统一**；每次使用 `freshen_poly` 换成新变量 |

**用途**（唯一）：让一个参数能对不同的行各读一次——join 需要。

```cagara-fragment
q = (p : expr ??r string) =>
  (x & where (.pt_dt == p)) & leftJoin (y & where (.pt_dt == p)) (.<id == .>id)
```

| 标注 | 结果 |
|---|---|
| `??r` | ✅ 通过 |
| `?r` | ❌ 失败（一个行不能同时是两行） |

**限制**：`??r` **不能出现在结果位置**——那里它必须与某类型统一，
而它永不统一。

↳ 证据：§13；实现 `ty.rs:15-27`（`Poly`）、`infer.rs:1492`（`freshen_poly`）。

---

## 5. 隐式转换（11 条）

记 `a` 为实参类型、`e` 为期望类型，均 `resolve` 后。

| # | 从 | 到 | 前提 | 效果 |
|---|---|---|---|---|
| 1 | `Row` / `Empty` | `record_expr` | 4 槽 | 统一字段槽 |
| 2 | `record_expr` | `expr` | 各 4/3 槽 | 相位、行、输出行分别统一 |
| 3 | 标量 `s` | `expr g r s` | `s ∈ SCALARS` | `lift(s, ea[2])` |
| 4 | 标量 `s` | 标量 `e` | `s ∈ SCALARS` | `lift(s, e)` |
| 5 | `list a` | `expr g r (list a)` | `ea.len()==3` | 统一值槽 |
| 6 | `expr g r a` | `a` | **`r` 行自由** | 统一值槽（丢弃包装） |
| 7 | `expr row r (maybe bool)` | `expr row r bool` | `r` 是 `join` | 只统一相位与行，**值不变** |
| 8 | `expr` | `sortkey` | — | 报错：排序键须写方向 |
| 9 | `Row` | `winspec` | — | 转 `winspec` |
| 10 | `list a` | `list b` | `a ⟹ b` | 递归 |
| 11 | 任意 | 任意 | — | 先查 nullability 冲突，再 `unify` |

`SCALARS = {int, float, string, bool, date, timestamp}`。

### 5.1 规则 6 的合法性与保守性

规则 6 丢弃 `expr` 包装，**不是标准 subsumption**。它成立是因为 `r` 自由
意味着表达式不读任何行，退化为常量。

**保守性**：`is_row_free` 只在 `r` 是**未绑定变量**时触发，所以不会把真正
读行的表达式错判为常量。实测两个方向都正确。

↳ 证据：§15.3；实现 `infer.rs:2755`。

### 5.2 规则 7 是 SQL 三值逻辑的桥

SQL 已说 `NULL = anything` 永不为真，所以放宽 `maybe bool → bool` 在语义上
**正确**。若不放宽，三表 left join 的第二个 key 变 nullable 后无法书写。

替代方案 `?? 0` 生成 `COALESCE(key, 0)`——把 NULL 扩展行匹配到**真 key=0**
的行，语义错误。**规则 7 比它取代的建议更正确。**

↳ 证据：§15.4。

---

## 6. 字面量提升

```text
──────────────────────── (Lit)
Γ ⊢ n : int          （n 是整数字面量）

Γ ⊢ n : int   ⟹   Γ ⊢ n : float
Γ ⊢ n : int   ⟹   Γ ⊢ n : decimal p s
Γ ⊢ s : string ⟹  Γ ⊢ s : date
Γ ⊢ s : string ⟹  Γ ⊢ s : timestamp
```

**`bool` 无规则**：`true` 不能当 `int`。
**`float` 无规则到 `decimal`**：需要显式 `toDecimal`。

`lift` 只作用于**字面量**（三个调用点都传 `lit_name` 的结果），
**不是通用类型转换**。

| 转换 | 隐式 | 显式 | 理由 |
|---|---|---|---|
| `int → float` | ✅ | ✅ | 精确 |
| `int → decimal` | ✅ | ✅ | 精确 |
| `float → decimal` | ❌ | `toDecimal p s x` | 可能丢精度 |
| `string → date` | ✅ | ✅ | 日期形状 |

`int`/`string` 到未知类型时挂 `Cons::Lit`，在求解期默认化。

↳ 证据：§4.3、§15.7-15.8；实现 `infer.rs:2812`、`reduce.rs:340`。

---

## 7. 查询

```text
Γ ⊢ q : query r      Γ ⊢ e : expr row r s
──────────────────────────────────────── (Select)
Γ ⊢ q & select e : query s

Γ ⊢ q : query r      Γ ⊢ p : expr row r bool
────────────────────────────────────────── (Where)
Γ ⊢ q & where p : query r

Γ ⊢ q : query r      Γ ⊢ f : expr row r (row s)
────────────────────────────────────────────── (Update)
Γ ⊢ q & update f : query (merge r s)
```

**`update` 用 `merge`（右胜），`join` 用 `joinOverlay`（重名改名）。**
理由见 §2.3。

---

## 8. 约束系统

### 8.1 形式

```text
C ::= Overload(name, cands, target)   |  Filter(pred, row)
    | Project(fields, in, out)        |  Update(fields, in, out)
    | JoinOn(l, r, pred)              |  Set(kind, l, r)
    | Lit(literal, target)            |  Ascribe(expr, type)
    | Within(fields, row)             |  Omit(row, key)
    | Merge(l, r, out)                |  MapValue(mapper, row, out)
    | JoinOut(side)
```

### 8.2 生成与求解

**约束在推断期一次性生成**，来源：`overload_type`、`prim_type`、
`ascribe`/`within` 等。

**求解是消除**：

```text
solve: 循环
  对每个 pending 约束 c:
    step(c) = Solved → 丢弃
    step(c) = Wait   → 保留
    step(c) = Fail   → 返回错误
  若本轮无任何 Solved → 返回（不动点）
```

### 8.3 终止性

**命题 8.1**：`solve()` 终止。

**证明**：测度为 `|pending|`。

1. 13 个 `step_*` **均不生成约束**（枚举全部函数体：`pending.push` 出现
   0 次、`self.solve()` 出现 0 次）。
2. 每轮：若有任一 `Solved`，`|pending|` 严格减 1；若全部 `Wait`，
   循环返回。
3. `|pending|` 是非负整数，故最多迭代 `k₀ + 1` 次。∎

**这条性质源于架构**：约束由推断期生成完毕，求解器只消除。
它是 *constraint solver*，不是 *constraint propagation*。

**实测**：插桩统计求解期推入数，跑移植代码得 0。

**边界**（论文须区分表述）：

| 机制 | 性质 |
|---|---|
| `solve()` | **收敛**（已证明） |
| `check_def` 递归 | 有界拒绝（`active` 栈 + 循环被拒） |
| `unify` 深度 | 有界拒绝（`MAX_UNIFY_DEPTH = 512`） |
| `normalize` 预算 | 有界拒绝（`MAX_DEPTH`/`MAX_WORK`） |

↳ 证据：§12、§16。

---

## 9. 重载选择

三层：

1. **`fitting`**：试统一，能统一的留下。**精确**，无启发式。
2. **`prefer`**：多于一个时按 `match_score` 打分，最高者胜。
3. **推迟条件**：唯一最高分**还不够**——`ranked_on_resolved_arguments`
   必须为真（参与比较的参数类型已解析）。否则整个决策推迟到仲裁。

**分数相等 = 歧义**，从不按声明顺序静默取一。

### 9.1 传递性

**命题 9.1**：对固定实参，`match_score` 给出标量，排序传递。

多参数求和仍是标量；`(expr, Con)` 与 `(Con, expr)` 对 `(expr, expr)` 各得 2，
判为歧义而非静默选择。

**所以不需要用偏序替换评分。** 需要的是把「已解析」判据精确化
（现在的 `any_resolved_argument` 检查值类型是否 `Var`，是近似）。

↳ 证据：§14。

---

## 10. 递归与顺序

```text
定义在上方且已检查     → 用其 memoized scheme
定义在下方（前向引用）  → 内联检查
定义正在被检查         → 报错「refers to itself; recursion is not supported」
```

**无 `fix`、无 `letrec`**：递归被显式拒绝，这让类型检查保持 HM 的可判定性。

↳ 证据：`TYPE-SYSTEM-AUDIT.md` §11；实现 `infer.rs:115-147`、`active` 栈。

---

## 11. 开放问题

如实列出，不回避：

1. **可判定性**：整个检查（不只是求解）是否多项式时间？现在只有
   「求解收敛」和「递归被拒」两条，未给复杂度。
2. ~~**主类型**：延迟约束是否破坏最一般类型的唯一性？~~ —— **已实测，
   不破坏**：见 §11.1。约束随 scheme 量化并在使用处重解；唯一未证的是
   「全局唯一主类型」本身，实测无例外。
3. **完备性**：是否存在该解而求解器求不出的约束集？未证明。
4. **规则 6 的保守性**：`is_row_free` 是充分条件但未证必要。
5. **`float → decimal` 的语义**：现在要求显式，但未形式化「精度损失」的判据。

### 11.1 主类型：延迟约束不破坏它

原来这条写的是「未证明」。做了实测之后可以给出更强的陈述，并且——重要的是
——**记下一个我自己踩过的错**，因为它说明这类断言有多容易写错。

**机制**。一个定义被泛化成带限定词的 scheme：

```text
generalize(τ, C) = ∀a. C a => τ
```

`Scheme` 同时携带 `ty` 和 `cons`（`infer.rs:1607` `generalize`），
`instantiate` 把两者一起换成新的（`infer.rs:1488`）。所以延迟约束不是「丢掉」——它随
scheme 一起被量化，每次使用处重新求解一次。这是 qualified type 的标准形态。

**实测**（全部由脚本对 `--types` 做差分，不靠读代码）：

| 检查 | 结果 |
|---|---|
| 80 组定义×使用顺序随机排列（含 join、mapValue、omit、capture） | **0 差异** |
| 48 组定义排列 + 无关定义插入 | **0 差异** |
| 同一 scheme 两次实例化（`mv "nullable"` / `mv "list"`） | 各自求得正确结果 |
| scheme 携带的约束在使用处被违反 | **报错**，不是沉默 |
| 定义处无法求解、只能在使用处求解 | 保留为最一般形式 |

最后一项是最有说服力的：

```text
a = x => x & omit "id"
a : query ?a -> query (removeKey "id" ?a)
```

`omit` 的约束在定义处**不可能**求解（`?a` 未知），它就以约束的形式留下，
带着 `?a` 一起被量化。这正是最一般类型该有的样子。

**字面量也一样**。`k = 1` 打印成 `k : int`，看着像是被钉死了，但它在使用处
按字面量提升，所以下面两条**同时**成立：

```text
k = 1
a = someDecimalColumn + k          -- 可以
b = someFloatColumn + k            -- 也可以
```

`lift` 的 `Cons::Lit` 随 scheme 传播，使用处按字面量的规则重新判定。
`default_lits` 只决定「**没有上下文时**显示成什么类型」，不决定这个定义能
用在哪些类型上。

**我写错过一次，记在这里**。第一版这一节断言「`default_lits` 放弃了主类型」，
并给了一个反例：

```text
k = 1
d : decimal 10 2 = k     -- 当时确实报错
```

那条报错是真的，但**原因不是默认化**——它是 §5 修掉的那个 bug：`coerce` 的
裸标量规则要求目标构造子无参数，于是 `decimal p s` 被排除在外。修好之后这条
就能通过，反例随之消失。教训是：一个「理论缺陷」可能只是实现里的一行守卫，
在把它写进文档之前该先排除这种可能。

**能说到什么程度**：

| 命题 | 状态 |
|---|---|
| 延迟约束随 scheme 量化，使用处重解 | ✅ 实测，机制清楚 |
| 类型与定义/使用顺序无关 | ✅ 实测（128 组排列，0 差异） |
| scheme 携带的约束在使用处被强制执行 | ✅ 实测（负例报错） |
| 字面量定义在使用处保持可提升 | ✅ 实测（int/decimal/float 三种目标） |
| **全局有唯一主类型** | 未证；**实测未见任何反例** |

最后一行保持「未证」是对的：实测无例外不等于不存在，而主类型的标准证明
（Wright 的 coherence 或 qualified type 的 entailment 论证）没有在这里做过。
但「未证明」已经从「不知道会不会坏」变成了「机制清楚、实测无例外」。

↳ 证据：本节表格全部来自对 `target/release/cagara --types` 的脚本化差分；
scheme 量化在 `infer.rs:1607`、实例化在 `infer.rs:1488`，
默认化在 `infer.rs:794`。

---

## 12. 证明与实测索引

| 结论 | 类型 | 位置 |
|---|---|---|
| phase `≤` 是偏序；`mix` 是其部分最小上界 | 命题 + 实测（16 格） | §3 |
| phase 无唯一极大元（`agg`、`win` 皆极大） | 命题 | §3 |
| `place`/`mix`/`nested` = 同一偏序的三读 | 定义 + 实测（20+16 格） | §3.1 |
| 行操作是四个函数、一种中性项 | 定义 | §2.3 |
| `merge` ≠ `joinOverlay`（重名时覆盖 vs 改名） | 定义 + 实测 | §2.3, §7 |
| phase 多态 = `∀g` | 观察 + 实测 | §11 |
| 延迟约束随 scheme 量化并在使用处重解 | 实测（128 组排列，0 差异） | §11.1 |
| 字面量定义在使用处保持可提升 | 实测 | §11.1 |
| 全局唯一主类型 | **未证**，实测无例外 | §11.1 |
| `??r` = 手写 ∀-elimination | 定义 + 实测 | §13 |
| 11 条 coercion | 定义 | §15 |
| 求解器终止 | **证明** | §16 |
| 重载传递性 | **证明** | §14.4 |
| 求解耗时线性 | 实测 | §12.5 |

**没有一处是「大概是」**：每条都标注了它是被证明的、被实测的，还是被观察的。

> 「位置」列的 `§13`/`§15`/`§16` 指的是 `CORE-CALCULUS-V2.md` 的章节——
> 那份文档是论证与实测出处。本文自身的章节只有 §1–§13。

---

## 13. 与 `EFFECT-SYSTEM.md` 的分歧清单

`EFFECT-SYSTEM.md` 是**定义**，本文是**实现**。两者目前一致的部分不列；以下是
实现尚未符合定义的地方，以及为什么每一条**不应**用改定义的方式解决。

| # | 定义（`EFFECT-SYSTEM.md`） | 实现现状 | 判断 |
|---|---|---|---|
| 1 | §4 `Expr g r` 是 graded monad，`join` 的 grade 是 `mix g g'` | 行为符合（`agg` 套 `row` 被拒），但结构未显式 | 缺一层抽象，不是错 |
| 2 | §5 隐式转换分 A/B/C/D 四类 | 已按类**标注**（`infer.rs` 的 `coerce`），但分支顺序不能重排——match 优先级是规则的一部分 | 部分完成；D 仍存在（实现需要） |
| 3 | §5.5 类 D（`record_expr`/`sortkey`/`winspec`）是实现的中间表示 | 作为 `coerce` 的正式规则存在，现已标为 D | 理论应删除，实现需要它们 |
| 4 | §5.4 的 SQL 桥是**定理**（由 SQL 语义推出） | 注释里也这么写 | ✅ 一致 |
| 5 | §5.2 `Expr` 对值索引是 functor，且保 grade | 分散在规则 3/5/10 | 等价，但看不出是同一个东西 |
| 6 | §7.4 `??r` 是**参数位置的 rank-2 行多态** | 与定义一致 | ✅ 一致（本条原写作「实现缺口」，**已更正**，见下文） |
| 7 | §7.5.5 `??` 只在行位置有意义 | 曾在值位置被接受，现已修 | ✅ 已一致（见下文） |
| 8 | §7.5.3 `(k a) \& (k a)` 是**真**无限类型 | 类别正确；消息已改为可操作 | ✅ 已一致 |
| 9 | §5.3.1 (Drop) 在**每条擦除路径**上都要有「不读行」条件 | 标注路径漏了检查，读行的表达式可被当成裸值（SQL 仍读列） | ✅ 已修 |

**第 1 条与 §11.1 的关系**：§11.1 实测了「延迟约束不破坏主类型」，那是对
*约束层*的结论；第 1 条是对 *graded monad 层*的观察，两者不冲突。

**第 6 条原先写错了，保留原文与更正**：我曾写「`??r` 理论上多余，标准 row
poly 应能替代它，只是实现没跟上」。**这是错的。**

错在把 **HM 的 lambda 参数单态性**当成了实现缺陷。HM 的概括发生在 `let`，
不在 `λ`：函数体里一个参数的 `?r` 在第一次使用处就被绑定，第二次使用必须
是同一个行。要让同一参数在两个不同行上各用一次，它的类型必须被 **rank-2**
量化：

```text
two = (p : expr ?r date) => (x & where (.d == p)) & leftJoin (y & where (.d == p)) …
-- error: no column `id`                                  ← 标准 HM，正确行为
two = (p : expr ??r date) => …                            ← 通过
```

`??r` 就是这个 rank-2 量化的手写形式（`Ty::Poly` 永不统一，每个使用点换新
变量）。它是**定义性质**的实现，不是补丁。移植代码里需要它是对的。

精确的能力边界：`??r` 只对**行**索引做 rank-2，不对值类型做——`(p : expr ??
r date)` 不能一处当 `date`、另一处当 `string`。所以它是「行索引的 rank-2」，
不是完整 rank-2。

仍然存在的真实缺陷只有一条，是**消息**而非规则：`f : expr ??r date -> expr
??r date = x => x` 报 `expected ??r, found ??r`——两边都打印成 `??r` 却说不
匹配，读者无法理解。
