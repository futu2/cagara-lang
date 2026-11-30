# 类型系统审计：实现 vs 理论

> 目的：在做论文之前，把**实现里实际运行的规则**逐条写出来，标出与
> `CORE-CALCULUS.md` 草案的分歧，并判断每一处分歧是「实现缺陷」还是
> 「草案太理想」。这是理论优先重构的事实基础。
>
> 方法：只记录从代码可读出的规则，不写"应该是"。每个数字/规则都可追溯
> 到文件与行号。

---

## 0. 一句话结论

实现的推断是 **Hindley–Milner + 行多态 + 一个隐式的 phase 参数**。前两者有
清晰的理论，第三个没有：`expr` 的 phase 是**由上下文推断的、语法上看不见的
类型参数**，它使「同一个 surface 类型在不同位置有不同含义」。

这是"乱七八糟"感的来源，也是论文必须先解决的形式化缺口。

---

## 1. 类型表示（`check/ty.rs:10`）

```rust
enum Ty {
    Var(u32),                 // 统一变量
    Rigid(u32, String),       // 签名里的刚性变量，只与自己统一
    Poly(u32, String),        // ??r —— 每次使用各自实例化
    Gen(u32),                 // scheme 的量化变量
    Con(&'static str, Vec<Ty>),
    Nat(u32),                 // decimal 的精度/标度
    Fun(Box<Ty>, Box<Ty>),
    Row(Vec<(String, Ty)>, Box<Ty>),
    Empty,
    MapKey(Box<Ty>, Box<Ty>),
    KeyAffix(&'static str, String),
    Merge(Box<Ty>, Box<Ty>),
    MapValue(Box<Ty>, Box<Ty>),
    RemoveKey(Box<Ty>, Box<Ty>),
    Sym(String),              // 字符串字面量当类型用
}
```

### 1.1 与 Kind 的不一致

`Kind` 只有四个（`check/ty.rs:321`）：

```rust
enum Kind { Type, Row, KeyMap, ValueMap }
```

但 `Ty` 里有 **15 个变体**，其中 `Nat`、`Sym`、`KeyAffix` 都不属于任何一个
kind，`Fun`/`Row`/`Empty` 的 kind 依赖参数。**实现里没有 kind 检查的通用
机制**，只有一处特例（`infer.rs:1187`，`expected_kind == Kind::KeyMap`）。

草案 §1 定义了：

```text
K ::= Type | Row | Phase | Card | Dialect | Weight
```

对比：草案有 `Phase` 这个 kind，实现没有 —— phase 被编码成 `Con("expr", ..)`
的第一个参数。**这是第一个需要拍板的设计点。**

---

## 2. 表面类型 → 内部类型（`conv`，`infer.rs:846`）

`conv(t, phase, names)` 的 `phase` 参数来自上下文。它对 `expr` 的处理
（`infer.rs:975-1000`）：

```rust
"expr" => {
    let r = self.conv(&args[0], phase, names)?;
    // expr ?r (row ?s) 是一条特例，走 record_expr
    if is_row_app(&args[1]) { return Ok(record_expr(phase, r, fresh_row(), output)); }
    let a = self.conv(&args[1], phase, names)?;
    Ok(expr(phase.clone(), r, a))   // ← 插入用户没写的第三个参数
}
```

phase 从哪来（`infer.rs:836-843`）：

| surface 形状 | 传入的 `phase` |
|---|---|
| `expr ?r a` | **`self.fresh()`** —— 一个新统一变量 |
| `expr agg ?r a` | `con("agg")` |
| `expr win ?r a` | `con("win")` |

**结论**：表面的 `expr ?r a` 实际含义是 `expr g ?r a`，其中 `g` 是**待统一
的变量**。用户看不到它，但它参与统一，失败时的报错来自它。

### 2.1 更正（第 3 轮实测）

**这一节的判断是错的。** phase 不是「由上下文继承」，而是**由签名自身形状
决定**（`infer.rs:820-843`）：

| 签名形状 | phase |
|---|---|
| `expr ?r a` | **fresh 变量 → 被 `generalize_with` 量化** |
| `agg (expr ?r a)` 作参数 | `agg` |
| `win (expr ?r a)` 作参数 | `win` |
| 同时有 agg 和 win 参数 | 报错 |

也就是说 `expr ?r a` 是 `∀ (g : Phase). expr g ?r a` 的 HM 形式——
**已经是显式量化，只是语法上不写出来**（HM 的标准做法）。

实测：

- `expr ?r int -> expr ?r int` 在 row 位置和 agg 位置**都能用**
- `agg (expr ?r int) -> ...` **只能**用在 agg 位置

`scheme_result_expr`（`ty.rs:610`）的注释也证实：「A variable phase in a
polymorphic signature: the call site's own phase is what matters」。

所以这不是实现缺陷，是**文档缺失**：用户看不出 `agg (expr ...)` 这个形状
会锁定 phase。详见 `CORE-CALCULUS-V2.md` §11。

真正的剩余问题：
1. `scheme_result_expr` 对变量 phase 一律报 `Phase::Row`（近似，非精确）
2. 用户无法**显式**要求某个 phase（只能通过 `agg (expr ...)` 间接表达）
3. `expr agg ?r` 语法上不存在（`expr` 只收 2 个类型参数）

**出路**（见 §7）只适用于「若要加显式语法」，不是修 bug。

---

## 3. Phase 代数（`rules.rs:96`）

```rust
mix(a, b) -> Result<Phase, String>
```

推导出的完整真值表：

```
            Const      Row      Agg      Win
Const       Const      Row      Agg      Win
Row         Row        Row      ERR      Win
Agg         Agg        ERR      Agg      ERR
Win         Win        Win      ERR      Win
```

性质（**实测**，16 格全跑，非对称 0、非结合 0）：

- **可交换**：`mix(a,b) == mix(b,a)`
- **可结合**：`mix(mix(a,b),c) == mix(a,mix(b,c))`（在两边都有定义时）
- **`Const` 是单位元**
- **`Row` 是 `Agg` 的零元**：`mix(Row, Agg) = ERR`
- **`Win` 吸收 `Row`**：`mix(Row, Win) = Win` —— 但 `mix(Agg, Win) = ERR`

### 3.1 代数结构：不是格，是半序森林

把 `mix` 看成部分运算，`ERR` 表示无定义。定义部分给出一个偏序：

```
Const ≤ Row ≤ Win
Const ≤ Agg
```

`Agg` 与 `Row`、`Win` 都**不可比较**，因此：

- `Row ⊔ Agg` 无定义
- `Agg ⊔ Win` 无定义

**所以 `(Phase, mix)` 不是 join-semilattice**，而是"四点上带有两个无定义
join 的部分半格"。这个刻画比"Phase: Row|Agg|Win"精确得多，论文应这样写，
并解释为什么 `Agg` 与 `Row` 无 join（语义上：聚合消费行，不能与行共存）。

另有一条（`rules.rs:120`）：

```rust
fn nested(what, p): Const | Row => Ok, Agg => Err, Win => Err
```

即聚合/窗口不能嵌套。

**这三条（mix、nested、以及 §2 的 phase 推断）合起来是实现的 phase 系统，
草案 §1 只说 "Phase：Row | Agg | Win"，没有给代数。**

---

## 4. 隐式转换（`coerce`，`infer.rs:2705`）

**更正（第 7 轮）：实际是 11 条，不是 4 条。** 当时只 grep 了 `Ty::Con`
开头的几条，漏了 `Row`/`Empty`/`list` 与末尾的兜底分支。完整列表见
`CORE-CALCULUS-V2.md` §15。

四处，全部围绕 `expr`：

| 从 | 到 | 条件 |
|---|---|---|
| `Row` / `Empty` | `record_expr` | `ea.len() == 4` |
| `record_expr` | `expr` | `ra.len() == 4` |
| 标量 `s` | `expr` | `s ∈ SCALARS`（6 个） |
| `list a` | `expr` | `ea.len() == 3`，且 `a` 与 `ea[2]` 统一 |

`SCALARS = ["int","float","string","bool","date","timestamp"]`
（`check/reduce.rs:215`）。

**这是"标量自动提升为表达式"**，等价于一条 subsumption：

```
s ∈ {int,float,string,bool,date,timestamp}
────────────────────────────────────────── (scalar→expr)
Γ ⊢ e : s    ⟹    Γ ⊢ e : expr g r s
```

注意**没有反向规则**（`expr` 不能降为标量）——除了 V2 §15 的规则 6，它适用于
**行自由**的表达式。

`decimal p s` 不在 `SCALARS` 里。第 9 轮查证：这是**设计一致**而非缺口 —
`lift` 只提升**字面量**，而 `float → decimal` 可能丢精度，所以要求显式
`toDecimal 18 2 x`。真正不对的只是 `lift` 的注释措辞，已改。见 V2 §15.7-15.8。

---

## 5. 行多态的两个变量（`Ty::Poly` vs `Ty::Rigid`）

| 写法 | 变体 | 统一行为 |
|---|---|---|
| `?r` | `Var` 或 `Rigid` | 普通统一 / 只与自己 |
| `??r` | `Poly(u32, String)` | **永不统一**，使用点被 `freshen_poly` 换成新变量 |

`Poly` 的存在理由（`ty.rs:15-27` 注释）：一个 helper 拿一个行，若用 `?r`，
它在 join 两侧是两个不同的行，统一就会报错；`??r` 让每次使用各自实例化。

**这是一个真实的、有理论对应物的设计**（对应 row-polymorphism 的
∀ 与 skolem 的区别），但实现用"永不统一 + 使用点刷新"实现，
而不是标准的 ∀-elimination。论文需要说清等价性。

---

## 6. 约束（`Cons`，`ty.rs:329`）

延迟求解的约束有 13 种：`Overload`、`Filter`、`Project`、`Update`、`JoinOn`、
`Set`、`Lit`、`Ascribe`、`Within`、`Omit`、`Merge`、`MapValue`、`JoinOut`。

它们由 `solve()` 分派 `step_*`。**这套延迟约束没有出现在草案 §4 的 typing 规则里**
——草案只给了推理规则，没给"约束生成 + 求解"这套机制。

这可能是论文里最有价值的部分：**把 SQL 的语义约束（聚合必须分组、join 谓词
两侧的 row 必须匹配）表达成可判定的约束系统**，而不是在推断里做特例。

---

## 7. 与草案的分歧清单

| # | 草案 | 实现 | 性质 |
|---|---|---|---|
| 1 | `K ::= Type \| Row \| Phase \| ...` | `Kind` 只有 4 个，无 Phase | **需拍板**：phase 进 kind，还是用 `g` 位置参数 |
| 2 | `Expr (g :: Phase) r a` 显式 | `expr ?r a` 的 phase 被量化 | **原判"缺陷"错误**（见 §2.1） |
| 3 | `Query r s`（索引 monad） | `ty.rs` 里无 `Query`，用 `Con("query", [row])` | 需拍板：是否引入索引 |
| 4 | 未提约束系统 | 13 种 `Cons` + `solve` | **草案缺**：应写进 §4 |
| 5 | 未提 `??r` 语义 | `Poly` 永不统一 | **草案缺**：应写进 §2 |
| 6 | 未提隐式转换 | **11 条** `coerce`（原记 4 条） | **草案缺**：已写成 subsumption（V2 §15） |
| 7 | `Maybe A` 是内建类型 | `Con("maybe", [a])` | 一致 |

---

## 8. 建议的重构顺序

1. **先定 kinds**：给 `Ty` 的每个变体一个 kind，写 kind 检查规则。
   这一步决定了 `Phase` 是否是 kind。
2. **再定 `expr` 的 surface 形态**（§7 第 2 条）：三种选择见下。
3. **把 `coerce` 写成 subsumption 规则**，并证明其可判定。
4. **把 `Cons` 写成约束语言**，给生成规则与求解算法。
5. 最后才动实现。

### §8.1 `expr` 的三种可能

**A. surface 写全**：`expr row ?r a` / `expr agg ?r a` / `expr win ?r a`。
- 优点：语法即语义，`conv` 变成纯语法翻译。
- 缺点：每个签名多一个词，`prelude` 全部要改。

**B. 去掉内部 phase，用外层构造器**：`expr ?r a`、`agg (expr ?r a)`、`win (expr ?r a)`。
- 优点：`expr` 只有一个含义，phase 是结构。
- 缺点：`_+_` 等要同时接受 `expr` 与 `agg (expr)`，需要重载或子类型。

**C. phase 作为 kind 变量显式量化**：`expr (g : Phase) ?r a`，签名可写 `∀g.`。
- 优点：最贴近草案，能表达 `_+_` 的 phase 多态。
- 缺点：需要 kind 系统与显式量化，工作量最大。

> 倾向 **C**：它是唯一能解释"`_+_` 对 row 和 agg 都成立"的方案，而 A/B 要么
> 冗余要么需要重载。代价是真正实现 kinds，这正是论文需要的严谨性。

---

## 9. 字面量提升（`lift`，`infer.rs:2812`）

```
int    → int          （自反）
int    → float
int    → decimal p s
string → date
string → timestamp
int/string → Var       （记为 Cons::Lit 延迟解）
其它         → 普通统一
```

`Cons::Lit` 是延迟的：`int` 与 `string` 遇到未知变量时**不立即决定**，
而是挂起一个约束，等更多信息。这是实现"多态字面量"的方式。

**注意 `bool` 不在提升表里**：`true` 不能当 `int` 用。

---

## 10. 重载选择（`overload.rs`）

三步（`overload.rs:85`、`121`）：

1. `fitting(m, cands, target)` —— 试统一，能统一的留下（试完回滚）
2. `prefer(...)` —— 多于一个候选时打分
3. 分数来自 `match_score` → `param_score` + `value_score`

分数表（`overload.rs:229`、`260`，**启发式，非声明式**）：

| 候选参数 | 实参 | 分 |
|---|---|---|
| `expr ?r T` | `expr ?r T'` | `4 + value_score` |
| `expr ?r T` | `Var` | 1 |
| `maybe T` | `Var` | −1 |
| `expr ?r T` | `Con` | −4 |
| `Con` | `expr ?r T` | −2 |
| `Con` | `Var` | 0 |

`value_score` 再按 maybe/变量组合给 −3…+3。

**更正（第 6 轮）：这个判断过重。** 三条证据表明它不是无原则的打分器：

1. **只在参数类型已解析时生效**（`prefer` 的第三层
   `ranked_on_resolved_arguments`）。未解析时整个决策**推迟**到仲裁阶段，
   不猜测。
2. **分数相等 = 歧义**（`winners.len() > 1` → `ambiguous use`），从不因声明
   顺序静默取一个。
3. 每条分数都能读出意图：`expr` 参数配 `expr` 实参得 +4（行表达式要行索引
   参数），`maybe` 候选配未知实参得 −1（语言默认非空）。

**传递性**：对固定实参，每个候选得一个标量，标量比较必然传递。所以不存在
非传递性——更不需要用偏序替换。

**剩下的真实问题**：「已解析」的判据（`any_resolved_argument` 检查值类型
是否 `Var`）是近似，不是真正的信息充分性判据。论文应把它精确化。

详见 `CORE-CALCULUS-V2.md` §14。

---

## 11. 递归、前向引用与检查顺序

三条规则（`infer.rs:115-147`，`active` 栈在 `206`/`261`）：

| 情况 | 处理 |
|---|---|
| 定义在**上方**且已检查 | 用其 memoized scheme（`self.schemes`） |
| 定义在**下方**（前向引用），但不在栈上 | 用 `i < self.current` 判断：走缓存或内联检查 |
| 定义**正在被检查**（在 `active` 上） | **报错**：`refers to itself; recursion is not supported`，然后给一个 fresh 类型继续 |

关键的 soundness 修复（注释里记着）：早期"给 fresh 类型"会让
`q = q` 通过检查、只在 normalizer 报错。现在在**循环闭合处**就报，
错误信息明确说递归不支持。

`freshen_poly`（`infer.rs:1492`）：把 `Ty::Poly` 换成 `fresh_with(false, true, Kind::Row)`
的新变量，递归进入所有构造器。这实现了 §5 说的"每次使用各自实例化"。

**论文需要写清**：这不是一般的递归类型，而是**显式拒绝递归**（无 `fix`、
无 `letrec`）。这让类型检查保持 HM 的可判定性。

---

## 12. `record_expr` 的四个参数

`record_expr(phase, row, fields, output)`：

- `phase`：与 `expr` 相同的 phase
- `row`：输入行
- `fields`：字段表达式组成的行（每个字段是 `expr`）
- `output`：输出的行

`expr ?r (row ?s)` 这个 surface 形态会被转成它。这是 `select`/`update`
的参数字型。

**为什么需要 `output` 与 `fields` 分开**：每个字段有一个值类型，输出行要靠
阶段约束（`Cons::Project`）去验证并算出 `output`。

---

## 13. 完整分歧清单（更新）

| # | 草案 | 实现 | 性质 |
|---|---|---|---|
| 1 | `K ::= Type \| Row \| Phase \| ...` | `Kind` 只有 4 个，无 Phase | **需拍板** |
| 2 | `Expr (g :: Phase) r a` 显式 | `expr ?r a` 的 phase 被量化 | **原判"实现缺陷"错误**，是 HM 标准做法（§2.1） |
| 3 | `Query r s`（索引 monad） | 无 `Query`，用 `Con("query", [row])` | 需拍板 |
| 4 | 未提约束系统 | 13 种 `Cons` + `solve` | **草案缺** |
| 5 | 未提 `??r` 语义 | `Poly` 永不统一 | **草案缺** |
| 6 | 未提隐式转换 | **11 条** `coerce` | **草案缺** | ✅ V2 §15 |
| 7 | `Maybe A` 内建 | `Con("maybe", [a])` | 一致 |
| 8 | 未提 phase 代数 | `mix` 是部分半格森林 | **草案缺，且是本轮实测结论** |
| 9 | 未提字面量提升 | 5 条 + `Cons::Lit` | **草案缺** |
| 10 | 未提重载 | 启发式评分 | **草案缺，且最难形式化** |

---

## 14. 论文可以立刻用的三个硬结论

1. **`(Phase, mix)` 是一个带两个无定义点的交换半格**（§3.1，实测 16 格
   交换 0 反例、结合 0 反例）。这解释了为什么 `Agg` 与 `Row` 不能混合。

2. **`expr` 的 phase 是隐式类型参数**（§2），这是唯一一处"surface 类型
   形状不等于内部类型形状"的地方。

3. **约束系统是延迟的、可判定的**（13 种 `Cons`，`solve` 分派），
   这让 SQL 的语义检查（聚合必须分组、join 谓词行匹配）变成类型检查的
   一部分，而不是后置验证。**这可能是最值得写的部分。**

