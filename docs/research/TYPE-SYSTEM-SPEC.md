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

### 2.1 唯一表示

`expr :: Phase → Row → Type → Type`

**三个槽，一个不少**：没有「省略 phase 用两槽」的第二种形式。曾经存在过，
实测确为死代码（把两槽路径改成 `panic!` 跑全量测试，一次也不触发），已删除。
`is_row_free` 现在 `debug_assert!(ea.len() == 3)`。

**`agg` 和 `win` 不是独立类型。** 一个聚合表达式就是 `expr agg r a`。必须区分
两个不同的东西：

| 形式 | 含义 | 是类型吗 |
|---|---|---|
| `expr(con("agg"), r, a)` | 一个聚合表达式 | ✅ 唯一的表示 |
| `con("agg")` = `Con("agg", [])` | **phase 值本身**（第一槽） | ❌ 索引，不是类型 |
| `Con("agg", [inner])` | 旧形式：整个聚合表达式 | ❌ **已消除** |

前两者容易混淆，因为都叫 `agg`。第三者是历史遗留，见 §2.2。

### 2.2 曾经有两套表示（已消除）

`expr(agg, r, a)` 与 `Con("agg", [inner])` 曾并存，同一个概念两条路径产生两个
类型，下游每个读取点都要写两个分支。已统一为前者（`prim_type` 改为构造
`expr(con("agg"), r, a)`）。

**留一个必须知道的坑**：`scheme_result_expr` 里的 `Con("agg", _)` 分支**不是**
遗留。它命中的是 `Con("agg", [])`——**零参数**，那是 phase 值本身（`expr` 的
第一槽），不是旧形式。模式匹配无法区分两者（都写成 `Con("agg", _)`），所以该
分支必须保留并注释清楚。

↳ 证据：`CORE-CALCULUS-V2.md` §2、§11。

### 2.3 行操作：一个中性项

理论在 `EFFECT-SYSTEM.md` §7（四个函数、中性项、交换性）。本节记实现形态。

**中性项只有一种形状**：

```text
Neutral ::= stuck(op, [operand…])        op ∈ {merge, joinOverlay, mapValue, removeKey}
```

**不**是每种操作一个 `Ty` 变体。这个区别有代价：曾有三种变体并存，每个读取点
要写三遍分支，导致 `zonk` 只重新归约了 `merge`，另外两个**永不归约**——一个
延迟的包装

```cagara-fragment
mv = w => q => q & mapValue w
a = users & mv "nullable"
```

类型检查正确，但**打印**成 `query (mapValue "nullable" {…})`，而不是它计算出的
行。根因是同一组操作有两份手写分派表。现在只有一份 `apply_row_op`。

**构造子即归约**：每个操作有一个智能构造器（`merge_rows`、`join_overlay`、
`map_value`、`remove_key`），能算就直接算，不能算才返回中性项。

**归约入口**：

| 函数 | 何时调用 | 作用 |
|---|---|---|
| `apply_row_op(op, args)` | `whnf`、`zonk` | 重新应用一次，能算则算 |
| `whnf` | `coerce`、`unify` | 比较前求弱头范式 |
| `zonk` | 打印、`--types`、阶段检查 | 记录/显示前替换并归约 |

**不可归约的两种情况**：

- 操作数仍是变量 → 等待
- 操作数**永远**不会确定（缺列 / 未知包装）→ 由拥有该操作的阶段报错
  （`step_omit`、`step_map_value`），比较层面当作「不知道」而不是「失败」

↳ 证据：`CORE-CALCULUS-V2.md` §5；实现 `ty.rs` 的 `RowOp`/`apply_row_op`、
`unify.rs` 的 `whnf`/`zonk`、`row.rs` 的 `Row::of_ty`。

---

## 3. Phase 代数（实现视角）

理论的完整陈述在 `EFFECT-SYSTEM.md` §3：`mix` 是偏序的部分最小上界，
`const ≤ row ≤ win`、`const ≤ agg`，`agg` 与 `win` 都极大且不可比。
本节只记**实现如何承载它**。

### 3.1 一次定义，三处引用

`place`、`mix`、`nested` 曾是三张各自写就的表，描述同一组四点。现在只有一个
关系 `Phase::is_below`，三者都从它推出：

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

**`over` 不是偏序的边**。`over : winspec ?r -> agg (expr ?r a) -> win (expr ?r a)`
是一个函数，把 `agg` 变成 `win`；不蕴含 `agg ≤ win`（实测：`win` 仍不能出现在
只接受 `agg` 的位置）。见 `EFFECT-SYSTEM.md` §10。

↳ 证据：`CORE-CALCULUS-V2.md` §3；实测 16 格：非对称 0、非结合 0。
重写前后逐字对比错误消息一致（`13143b3`）。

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

> 本节是**实现视角**：逐条列出 `coerce` 的分支，含槽位与函数调用。
> `EFFECT-SYSTEM.md` §5 是**理论视角**：同样这些分支分成 A/B/C/D 四类，
> 每类是一条规则及其推论。两者描述同一个函数；读这一节查实现，读那一节
> 理解为什么。

| # | 从 | 到 | 前提 | 效果 |
|---|---|---|---|---|
| 1 | `Row` / `Empty` | `record_expr` | 4 槽 | 统一字段槽 |
| 2 | `record_expr` | `expr` | 各 4/3 槽 | 相位、行、输出行分别统一 |
| 3 | 标量 `s` | `expr g r s` | `s ∈ SCALARS` | `lift(s, ea[2])` |
| 4 | 标量 `s` | 标量 `e` | `s ∈ SCALARS` | `lift(s, e)` |
| 5 | `list a` | `expr g r (list a)` | `ea.len()==3` | 统一值槽 |
| 6 | `expr g r a` | `a` | **`g ≤ row` 且 `r` 未绑定** | 统一值槽（丢弃包装） |
| 7 | `expr row r (maybe bool)` | `expr row r bool` | `r` 是 `join` | 只统一相位与行，**值不变** |
| 8 | `expr` | `sortkey` | — | 报错：排序键须写方向 |
| 9 | `Row` | `winspec` | — | 转 `winspec` |
| 10 | `list a` | `list b` | `a ⟹ b` | 递归 |
| 11 | 任意 | 任意 | — | 先查 nullability 冲突，再 `unify` |

`SCALARS = {int, float, string, bool, date, timestamp}`。

### 5.1 规则 6 的合法性与保守性

规则 6 丢弃 `expr` 包装，**不是标准 subsumption**。它成立是因为一个不读行的
表达式求值时不依赖任何行，所以它就是一个值。

**条件是两半，缺一不可**：

| 半 | 作用 | 少了它会怎样 |
|---|---|---|
| `g ≤ row` | 排掉聚合 | `sum .v` 的行是自由的，会被当成常量 |
| `r` 未绑定 | 排掉真正读行的 | `.a` 的 grade 是 `row`，会被当成常量 |

`is_row_free` 同时检查两者，所以不会把真正读行的表达式错判为常量。

**「`r` 未绑定」不是「`r` 为空」**：一个已把 `r` 绑成具体行的表达式**读**了
那一行，即使那行恰好是空行。实测 `(1 : expr {} int)` 不能当 `int` 用。

**这条曾在一条路径上失守**：标注 `(e : ty)` 的类型就是标注本身，所以
`(x : int)` 曾把读行的表达式变成裸值，而 SQL 仍读列。已修（见
`EFFECT-SYSTEM.md` §11.2）。

↳ 证据：`CORE-CALCULUS-V2.md` §15.3；实现 `is_row_free`。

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

一个定义被泛化成带限定词的 scheme：

```text
generalize(τ, C) = ∀a. C a => τ
```

`Scheme` 同时携带 `ty` 和 `cons`（`generalize`），`instantiate` 把两者一起
换成新的。所以延迟约束不是「丢掉」，是**随经量化**，使用处重新求解。这是
qualified type 的标准形态。

**最有说服力的证据**是一个在定义处**不可能**求解的 helper：

```text
a = x => x & omit "id"
a : query ?a -> query (removeKey "id" ?a)
```

`?a` 未知，约束就以约束的形式留下，带着 `?a` 一起被量化。

**字面量也一样**：`k = 1` 打印成 `int`，但 `Cons::Lit` 随 scheme 传播，使用处
按字面量重新判定——同一个 `k` 能服务 `int`、`float`、`decimal` 三种目标。
`default_lits` 只决定「没有上下文时显示成什么」，不决定这个定义能用在哪些类型。

**差分实测**：80 组定义×使用顺序随机排列（含 join、mapValue、omit、capture）
加 48 组插入无关定义，`--types` 输出**零差异**；负例确认 scheme 携带的约束在
使用处被强制执行。

**未证**：全局唯一主类型。实测无例外，但没做 Wright 的证明。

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
| 1 | §4 `Expr` 是 **applicative**，不是 monad（`join` 没有居民） | 行为符合；`agg` 套 `row` 被拒来自 `mix` 无定义 | ✅ 一致（本条原写作「graded monad」，**已更正**） |
| 2 | §5 隐式转换分 A/B/C/D 四类 | **已按类拆成四个函数**：`coerce_record_slot` / `coerce_value` / `coerce_sql_bridge` / `coerce_stage_entry` | ✅ 已完成 |
| 3 | §5.5 类 D 只有 `sortkey`/`winspec`/兜底不是类型规则 | 作为 `coerce` 分支存在，已标为 D | 不是类型规则，但删它收益小于风险 |
| 3b | §5.5.1 `record_expr` 的**两个行槽**（字段表达式 vs 输出值）携带真实信息 | 四槽实现，第三槽是 `fresh_row()` 由 `coerce` 填入 | ✅ 一致；应升格而非删除（本条原写作「实现细节」，**已更正**） |
| 4 | §5.4 的 SQL 桥是**定理**（由 SQL 语义推出） | 注释里也这么写 | ✅ 一致 |
| 5 | §5.2 `Expr` 对值索引是 functor，且保 grade | 分散在规则 3/5/10 | 等价，但看不出是同一个东西 |
| 6 | §7.4 `??r` 是**参数位置的 rank-2 行多态** | 与定义一致 | ✅ 一致（本条原写作「实现缺口」，**已更正**，见下文） |
| 7 | §7.5.5 `??` 只在行位置有意义 | 曾在值位置被接受，现已修 | ✅ 已一致（见下文） |
| 8 | §7.5.3 `(k a) \& (k a)` 是**真**无限类型 | 类别正确；消息已改为可操作 | ✅ 已一致 |
| 9 | §5.3.1 (Drop) 在**每条擦除路径**上都要有「不读行」条件 | 标注路径漏了检查，读行的表达式可被当成裸值（SQL 仍读列） | ✅ 已修 |

**第 1 条与 §11.1 的关系**：§11.1 实测了「延迟约束不破坏主类型」，那是对
*约束层*的结论；第 1 条是对 *effect 结构*的观察，两者不冲突。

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
