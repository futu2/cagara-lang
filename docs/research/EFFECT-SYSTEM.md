# Cagara 的 effect 演算

> 本文是**定义**。它先给出 Cagara 类型系统的形式结构，然后才问实现是否是它的
> 一个模型。与 `TYPE-SYSTEM-SPEC.md` 的分工：那份文档描述**实现**如何工作
> （每条规则可追溯到行号），本文描述**它应该是什么**（每个结论可由定义推出）。
>
> 两者不一致时，**本文优先**——继承自用户的要求：理论先定，实现去符合。
> `TYPE-SYSTEM-SPEC.md` 的 §14 记录了当前的分歧清单。
>
> 这三份文档的关系：
>
> | 文档 | 回答的问题 |
> |---|---|
> | `EFFECT-SYSTEM.md`（本文） | 这个类型系统**是**什么？ |
> | `TYPE-SYSTEM-SPEC.md` | 实现**如何**做到它？ |
> | `CORE-CALCULUS-V2.md` | 为什么是**这样**而不是那样？（论证与实测） |

---

## 0. 一句话

Cagara 的类型系统是 **HM + 行多态 + 一个 graded monad**，其中：

- **行**是记录类型，用 row polymorphism（PureScript 式）扩展；
- **grade** 是一个 `Phase`，说明表达式在查询的哪个位置可用；
- 约束系统是 HM 的 qualified type，不是额外的类型层；
- `Query` 是 indexed monad，`Expr` 是它的 graded 版本。

**本文把 §5 那张 11 条隐式转换的表拆成四类本质不同的东西**，因为把它们混在
一张表里正是它不优美的原因：那张表同时装了 functor 作用、grade 子类型、
SQL 语义桥，和运行期检查。

---

## 1. Kinds

```text
K ::= Type | Row | Phase | KeyMap | ValueMap
```

| Kind | 居民 | 作用 |
|---|---|---|
| `Type` | 标量、`maybe`、`list`、`Expr`、`Query`、函数 | 值 |
| `Row` | `⟨⟩`、`⟨l:T, … \| r⟩`、行变量 | 列集合 |
| `Phase` | `const`、`row`、`agg`、`win` | **effect grade** |
| `KeyMap` | `id`、`prefix s`、`suffix s`、`compose f g` | 列改名 |
| `ValueMap` | `nullable`、`nonnull` | 值包装 |

`Phase` 是 kind 而不是类型：它在 `Expr` 里做**索引**，不能作为值出现。
这不是实现细节——一个 grade 不是这个语言里的一等对象，就像 Haskell 的
`IO` 里没有 `()` 类型的值表示「我已经执行过了」。

↳ 实现审计：`TYPE-SYSTEM-SPEC.md` §1。

---

## 2. 类型

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s                  p, s ∈ Nat
       | maybe A
       | list A
       | Expr g r A                   g : Phase, r : Row
       | Query r                      r : Row
       | A -> B

r, s ::= ⟨⟩
       | ⟨l₁:A₁, …, lₙ:Aₙ | r⟩
```

### 2.1 `Expr g r A` 是三个索引

```text
Expr : Phase → Row → Type → Type
```

三个槽各有明确职责，**一个不少**：

| 槽 | 含义 | 谁决定它 |
|---|---|---|
| `g` | 这个表达式在哪个阶段求值 | 它被用在哪里（`select` / `agg` / …） |
| `r` | 它读哪个行 | 它引用哪些列 |
| `A` | 它产生什么值 | 它的操作 |

**`g` 和 `r` 是正交的**。`g` 说「何时」，`r` 说「读什么」。把它们合并成一个
索引（例如「行集合」）会失去 `select` 里同一行的多个表达式共享 `r` 但可能在
不同 grade 的能力。

### 2.2 `agg` 和 `win` 不是类型

**不存在** `Agg A` 这种类型。一个聚合就是 `Expr agg r A`。

```text
agg A  ≡  Expr agg r A        语法别名，r 省略
win A  ≡  Expr win r A
```

这条曾经不成立（审计里发现 `Con("agg", [inner])` 与 `expr(agg, …)` 两种表示
并存），已统一。

---

## 3. Grade 代数：**效应系统**，不是格

这是本文的核心。前几轮把 `Phase` 当成偏序来处理，那是对的但**不够**——
它没说清 grade 在组合时为什么这样算。

### 3.1 从效应看

`g` 说明一个表达式**会做哪一类求值**：

| grade | 含义 | 读了什么 |
|---|---|---|
| `const` | 不读行 | 字面量 |
| `row` | 读一行 | `.col` |
| `agg` | 读一整组 | `sum .v` |
| `win` | 读一个分区 | `rowNumber` |

这和 effect system 里「这个计算会做哪些效应」是同一个概念，只是效应是
**阶段**而非副作用。

### 3.2 组合是效应的**并**

两个表达式组合，结果的效应是两者之并。这给出 `mix`：

```text
mix : Phase → Phase → Phase ⇀ Phase        （部分函数）
```

**它为什么是部分的？** 不是「没定义」，而是**两个效应不能同时发生**：

| 不可组合 | 原因 |
|---|---|
| `row ⊔ agg` | 聚合消费整组，行表达式读单行；一个值不能同时是两者 |
| `agg ⊔ win` | 窗口在**已存在的**行分区上算；聚合正在产生那些行 |

这两条是**语义**的，不是语法限制。所以 `mix` 是部分函数不是缺陷——它正确
反映了两类求值不可交换。

### 3.3 部分函数 ⟺ 偏序

**命题 3.1**：`mix` 是一个偏序 `≤` 的部分最小上界：

```text
mix p q = r   ⟺   r 是 p、q 的最小上界

p ≤ q   ⟺   mix p q = q
```

即：

```
          win
           │
          row        agg
           ╲        ╱
           const
```

**证明**：直接验证 16 格。`const` 是单位元（`mix const p = p`），给了自反与
底；`mix p q = q ∧ mix q p = p` 只在 `p = q` 时成立，给了反对称；结合律逐格
验证。上界与最小性由 `mix` 的定义直接读出。∎

**没有唯一极大元**：`agg` 与 `win` 都极大。这是两处 undefined join 的等价说法。

**一个常见的误读**：`over : winspec ?r -> agg (expr ?r a) -> win (expr ?r a)`
是一个把 `agg` 变成 `win` 的**函数**，很容易被读成 `agg ≤ win`。它不是：

| 问题 | 对象 | 答案 |
|---|---|---|
| `over` 能消费 `agg` 产生 `win`？ | 函数 | ✅ |
| `win` 能出现在只接受 `agg` 的位置？ | grade | ❌ |

**一个函数改变了 grade，不蕴含两个 grade 可比。** 见 §10 第 4 条。

### 3.4 为什么要这个偏序：subeffecting

**规则 (Sub)**：`g ≤ g'` 时 `Expr g r A ⟹ Expr g' r A`。

直觉：一个不读行的表达式，放在需要读行的位置也合法（它只是不读而已）；
一个读行的表达式用在 `win` 位置也合法（窗口的分区键就是行表达式）。

这条规则是**唯一**的 grade 规则。所有「这个位置接受哪些 grade」的问题都是
它的特例：

| 位置 | `cap` | 于是接受 |
|---|---|---|
| `where` / 键 / join 谓词 | `row` | `{const, row}` |
| `select` | `win` | `{const, row, win}` |
| `agg` | `agg` | `{const, agg}` |

**`row` 位置不接受 `agg`** 是因为 `agg ≰ row`，不是另一条规则。

**这解释了为什么 §5 的 11 条表应该收缩**：`place` 那 8 个分支是 `(Sub)` 的
20 个实例，不是 8 条规则。

---

## 4. `Expr` 是 graded monad

这是把上面所有东西连起来的结构。

### 4.1 为什么是 monad

`Expr g r` 对固定的 `r` 是一个 monad：

```text
pure  : A → Expr const r A
join  : Expr g r (Expr g' r A) → Expr (mix g g') r A
```

- `pure` 给 `const`：一个字面量不读行。
- `join` 的 grade 是 `mix g g'`：嵌套的 effect 相加。
  **`mix` 无定义时 `join` 无定义**——这就是「`agg` 里不能有行表达式」的
  形式来源。

### 4.2 Monad 律

```text
join(pure x)                        = x
join(map pure e)                    = e
join(map join e)                     = join(join e)
```

第三条成立当且仅当 `mix` 结合——命题 3.1 给了。

### 4.3 `map` 保 grade 是**推出来的**，不是加的规则

`coerce` 的类 A（`A ⟹ B` 给出 `Expr g r A ⟹ Expr g r B`）看起来像一条独立
规则。它其实是**函子律**，而 `Expr g r` 是函子：

```text
map : (A → B) → Expr g r A → Expr g r B
map f (pure a) = pure (f a)
map f (join e) = join (map (map f) e)
```

`g` 在两边**逐字相同**，因为 `map` 的每个子句都只重写**值**的位置，
`pure` 的 `const` 与 `join` 的 `mix g g'` 都没动。所以「类 A 保 grade」
不是需要证明的定理，而是 `map` 的**类型**。

换个说法：值位置是函子的**参数**，grade 与 row 是**索引**。函子不可能改变
自己的索引——那是另一个函子。

实测：`toFloat .a` 的类型是 `expr row …`，与 `.a` 的 grade 相同。

**这条把 §5.2 的规则降级了**：它不是定义，是函子的类型约束。这也是为什么
§9 说类 A 应从 monad 结构推出——现在给出了。

**这条把 §5.2 的规则降级了**：它不是定义，是命题 3.1（`const` 是单位元）的
一个实例。这也是为什么 §9 说类 A 应从 `join`/`pure` 推出——现在给出了。

### 4.3.1 `r` 是 Reader 环境，所以 `join` 要求两侧同 `r`

`Expr g r` 的 `r` 是 **Reader 的环境**，不是「读过哪些行的记录」。判据很直接：

```text
u & select { x = .a + .b }        -- 同一个 u 的两列：可以
u & select { x = .a + v.b }       -- 两个查询的列：不行
```

若 `r` 是「读过的行的记录」，后者应当可以复合（并集）。它不行，说明 `r` 是
**单一环境**：一个表达式在**恰好一个**行上求值。

这解释了 `join : Expr g r (Expr g' r A) → Expr (mix g g') r A` 为什么内外槽
是**同一个** `r`——同一个环境。也解释了为什么 `Expr` 不是普通的 Reader
monad：Reader 的 `local` 能换环境，而这里不行（一条路径只能读一个行）。

### 4.3 `Query` 是 indexed monad

```text
pure  : Query r r
bind  : Query r s → (s → Query s t) → Query r t
```

索引是**行**而非 grade：查询的「效应」就是它的输入行。`&` 是 `bind` 的语法糖。

### 4.4 `Expr` 与 `Query` 的关系

```text
select : Query r → Expr row r (Row s) → Query s
```

`Expr` 的 grade `row` 正是被 `Query` 消费的那种。**这是 graded monad 与
indexed monad 的接合点**：一个 `Expr win` 也能给 `select`，因为 `row ≤ win`；
一个 `Expr agg` 不能，因为 `agg ≰ row`。

---

## 5. 隐式转换：四类，不是十一类

§5 那张表的问题不是「规则多」，而是**四种不同范畴的东西混在一起**。

### 5.1 分类

| 类 | 是什么 | 规则 | 在哪 |
|---|---|---|---|
| **A** | functor 作用 | `A ⟹ B` 给出 `Expr g r A ⟹ Expr g r B`、`list A ⟹ list B`、`maybe A ⟹ maybe B` | §5.2 |
| **B** | unit / subeffecting | `A ⟹ Expr const r A`；`Expr g ⟹ Expr g'`（`g ≤ g'`） | §5.3 |
| **C** | SQL 三值逻辑桥 | `Expr row (join r s) (maybe bool) ⟹ Expr row (join r s) bool` | §5.4 |
| **D** | 阶段入口 / 运行期检查 | `sortkey` 报错、`winspec` 转换、兜底 `unify` | §5.5 |

原来的 11 条按这个分类：

| 原 # | 新类 | 说明 |
|---|---|---|
| 3 | B | `s ⟹ Expr g r s`（unit） |
| 5 | B | `list a ⟹ Expr g r (list a)`（**就是** 3，因为 `list a` 是 value） |
| 1, 2 | D | `record_expr` 的槽位协调，是实现的中间表示 |
| 4 | A + `lift` | `s ⟹ t` 是标量间的 functor，`lift` 是它的字面量限制 |
| 6 | B（逆） | `Expr const r a ⟹ a`：`const` 为底时包装可丢 |
| 7 | C | SQL 桥，语义正确 |
| 8, 9 | D | 阶段入口 |
| 10 | A | `list a ⟹ list b` |
| 11 | D | 兜底 |

**收缩**：11 条 → 4 类 + 3 条实现细节。规则 3 和 5 合并，6 归入 B 的逆。

### 5.2 类 A：functor 作用

```text
A ⟹ B
───────────
Expr g r A ⟹ Expr g r B

A ⟹ B
───────────
list A ⟹ list B
```

`Expr` 对**值索引**是 functor，且这个作用**保 grade**（不改 `g`）。这解释了
为什么 `1 + 2.5` 得到 `float`：两个 `Expr g r` 的数值类型被提升到共同上界。

**边界**：`Expr` 的唯一参数是**值**，所以不接受函数（`A -> B` 不是 SQL 值）。
这不是限制，是范畴的边界：SQL 不返回函数。

### 5.3 类 B：unit 与 subeffecting

```text
──────────────  (Unit)
A ⟹ Expr const r A

g ≤ g'
──────────────────  (Sub)
Expr g r A ⟹ Expr g' r A
```

这两条一起给出「字面量可以用在任何位置」：先 `Unit` 升到 `const`，再 `Sub`
升到任意 grade。

**逆规则：`(Drop)`，条件是「不读行」**：

```text
──────────────────────────  (Drop)
Expr g r A ⟹ A     若 g ≤ row 且 r 还能增长（不读任何具体行）
```

**条件不是 `g = const`，是「这个表达式读了行没有」。** 这两件事不同：

| 情形 | 读了行？ | 可 Drop？ |
|---|---|---|
| `1 + 1`，`g = const`，`r` 未绑定 | 否 | ✅ |
| `yearOfDate currentDate`，`g = row`，`r` 未绑定 | 否 | ✅ |
| `.a`，`g = row`，`r = { a = int }` | **是** | ❌ |
| `sum .v`，`g = agg` | 否，但不是一个值 | ❌ |

所以判据是**两半**：`g` 不高于 `row`，**且** `r` 未被绑定成任何具体的行。
缺一不可——只看 `g` 会把 `sum .v` 当成常量（它的 `g` 是 `agg`，被第一半挡住），
只看 `r` 会把 `.a` 当成常量（它的 `r` 已被绑定，被第二半挡住）。

**为什么「不读行」等价于 `A`？** 因为一个不读行的表达式求值时不依赖任何行，
它就是一个值。这是 (Unit) 的逆，也是 `coerce` 规则 6 的形式依据。

#### 5.3.1 一个真实的 soundness 漏洞（已修）

(Drop) 的条件在**每条擦除路径**上都必须成立，而实现有两条：

| 路径 | 类型由谁定 |
|---|---|
| `coerce`（实参到形参） | 上下文 |
| **标注** `(e : ty)` | 标注本身 |

第二条漏了检查。`ExprKind::Ascribe` 的**类型就是标注的类型**，所以
`(x : int)` 把 `expr { a = int } int` 的类型直接变成 `int`——而生成的 SQL 仍然
读 `a`：

```text
u : query { a = int } = table "s" "u"
g = (x : expr { a = int } int) => (x : int)
main : query { v = int } = u & select { v = g .a }

-- 类型说 v = int，SQL 却读 a：
SELECT a AS v FROM s.u;
```

类型说这是个标量，值是行的函数。**这就是 soundness 的漏洞**，而且是 (Drop)
在这条路径上没被要求满足条件。

**已修**：推断路径的标注在内层读行时拒绝，并给出两条出路（用 `expr ?r t`
保留行，或写成 `select` 字段）。`select` 里的 `(.a : int)` **不受影响**——那里
标注走的是 *check* 路径，结果类型由阶段决定、仍是 `expr`，所以什么都没擦除。

**为什么这条以前没被发现**：`select` 里的用法是绝大多数，而它合法；只有把
标注放进一个**返回裸类型**的位置（函数体、`let` 绑定）才会触发。

↳ 实现：`infer.rs` 的 `ExprKind::Ascribe` 推断分支。

### 5.4 类 C：SQL 三值逻辑桥

```text
Expr row (join r s) (maybe bool)
────────────────────────────────
Expr row (join r s) bool
```

**值不变，只放宽类型**。SQL 自己说 `NULL = anything` 永不为真，所以这个放宽
在语义上是**正确的**；不放宽则三表 left join 无法写。

替代方案 `?? 0` 生成 `COALESCE(key, 0)`，把 NULL 扩展行匹配到真 key=0 的行
——**错误的语义**。

这是唯一一条「类型系统与底层逻辑不一致」的规则，所以它是**定理**而不是
**约定**：它由 SQL 语义推出，不是设计选择。

### 5.5 类 D：不是类型规则

`record_expr`、`sortkey`、`winspec`、兜底 `unify` 是**实现**的机制。理论上
它们应该消失：一个理想的实现直接从 §2 的类型和 §3 的 grade 规则推导。

保留它们是因为实现需要中间表示（`select` 的字段槽要和输出行协调）。
**这是实现细节，不是理论**，本文不为它们给规则。

**判据**：一条规则属于 A/B/C 还是 D？问「如果换一种实现，它还需要吗」。
`Unit`/`Sub`/SQL 桥需要，槽位协调不需要。

---

## 6. 约束：HM 的 qualified type

### 6.1 为什么 HM 不够

`select { x = .a }` 的输出行是 `{ x = ? }`，而 `?` 由字段表达式决定；字段名
决定输出行的**标签**。类型箭头说不出「标签由字段名决定」。

### 6.2 解法：限定词

```text
σ ::= ∀a. C a => τ
```

和 `show :: Show a => a -> String` 同构：约束随类型一起量化，使用处重新求解。

**关键性质**：`Scheme` 同时携带 `τ` 和 `C`，实例化时一起替换。所以
「延迟约束」不是丢弃，是**随经量化**。

### 6.3 约束语言

```text
C ::= Overload(name, cands, target)
    | Project(fields, input, output)
    | Filter(pred, row)
    | ...
```

13 种，每一种都是「某个阶段的类型规则需要知道的东西，但推断时还不知道」。

### 6.4 求解

```text
solve : 循环
  每个 pending c:  step(c) ∈ {Solved, Wait, Fail}
  无 Solved → 返回（不动点）
```

**命题 6.1**：`solve` 终止。

**证明**：测度是 `|pending|`。全部 13 个 `step_*` 都不推入新约束（枚举
函数体：`pending.push` 出现 0 次），所以每轮要么少一个，要么直接返回。∎

**这个证明比应得的简单**，因为它依赖一个**架构决定**：约束由推断期一次
生成完毕，求解器只消除。若将来某个 `step_*` 需要生成约束，证明必须重做。

### 6.5 主类型

**命题 6.2**：限定词不破坏主类型——`generalize` 与 `instantiate` 同时作用于
`τ` 和 `C`。

**这是标准的**：qualified type 的主类型定理（Wright 1995 的 coherence）适用。

**未证的**：全局唯一主类型。实测无例外（128 组排列，0 差异），但没有做
Wright 的证明。这个区别要写清：不是「大概对」，是「机制清楚、未证」。

---

## 7. 行：map 上的封闭函数集

### 7.1 行是映射

`Row` 就是 `Label ⇀ Type` 的有限表示。

### 7.2 四个函数

| 函数 | 语义 | 交换？ |
|---|---|---|
| `merge r s` | 并集，右侧覆盖 | ❌（右偏） |
| `joinOverlay r s` | 并集，重名者右侧改名 | ❌（冲突集取决于左） |
| `mapValue w r` | 每个字段套 `w` | — |
| `removeKey k r` | 去掉 `k` | ✅（`k ≠ j` 时） |

**`merge` 与 `joinOverlay` 是两个不同的函数**，不是一个带 flag 的。

### 7.3 中性项

```text
Neutral ::= stuck(op, [args])
```

**一个形状，不是每种操作一个**。函数应用到未知是中性项；操作数已知即归约。

**理论上这应该是一个普通的 neutral term**，和 λ 演算的弱头范式同构。实现
之前用三个变体表示，导致了归约路径分叉（见 `TYPE-SYSTEM-SPEC.md` §2.3）。

### 7.4 行多态，以及 `??r` 为什么**不是**多余的

标准 row polymorphism（PureScript 式）：`∀r. Query ⟨a | r⟩ -> ...`。

**先说清楚标准 HM 在这里给不了什么。** HM 的概括发生在 `let`，不在 `λ`：

```text
f = λp. (x & where (.d == p)) & leftJoin (y & where (.d == p)) …
```

`p` 是 **lambda 参数**，它的类型在 `f` 的**体内是单态的**——第二次使用时
`?r` 已经被第一次使用绑定成 `x` 的行，于是 `y & where (.d == p)` 要求 `y`
也有 `x` 的行。实测：

```text
two = (p : expr ?r date) => (x & where (.pt_dt == p)) & leftJoin (y & …)
-- error: no column `id`; available: pt_dt, oid
```

这不是 bug，是 **HM 的 rank-1 限制**。要让同一个参数在两个不同行上各用一次，
它的类型必须被**rank-2 量化**：

```text
two : (∀r. expr r date -> …) -> …
```

**`??r` 就是这个 rank-2 量化的手写形式。** `Ty::Poly` 永不与任何类型统一，
每个使用点由 `freshen_poly` 换成新变量——所以 `p` 在体内每出现一次，它的行
索引就各自独立。

**它只对行做 rank-2，不对值做。** 这一点必须说准确，因为它划定了 `??r` 的
能力边界：

| 索引 | `??r` 是否使其 rank-2 | 实测 |
|---|---|---|
| 行 `r` | ✅ | 上面两处 `where` 各自用不同的行 |
| 值类型 `A` | ❌ | `(p : expr ??r date)` 不能在一处当 `date`、另一处当 `string` |

所以 `??r` 精确地是「**行索引的 rank-2 多态**」，不是完整的 rank-2。

**它能不能用标准 row poly 替代？** 不能，至少不能只靠"写对签名"。区别在于
量化**发生在哪个位置**：标准 `∀r` 在 `let` 处概括，`??r` 在**参数处**引入
一个必须逐次实例化的约束。后者是 rank-2，前者是 rank-1——这不是同一个东西
的两种写法。

**一个真正多余的断言，我撤回。** 本文的早期版本写「`??r` 理论上多余，
标准 row poly 应能替代它」。那是错的，而且错法值得记录：我把**标准 HM 的
lambda 参数单态性**当成了「实现还没跟上理论」。它恰恰是 HM 的**定义性质**。
`??r` 不是补丁，它是这台机器上 rank-2 的实现方式。

**结果位置为什么不行。** `??r` 的机制是「每个**使用**换新变量」，而结果
位置没有"使用"可言——它要和调用方给出的类型统一，没有实例化点：

```text
f : expr ??r date -> expr ??r date = x => x        -- 报错
```

这不是缺陷。结果位置若要 rank-2，需要的写法是 `∀r. expr r A -> expr r A`，
其中两处的 `r` 是**同一个**被量化的变量——那是另一种量化（相同变量的往返），
不是 `??r` 的「每次使用各自独立」。所以 `??r` 出现在结果位置在**定义上**
就无意义。剩下的是消息缺陷，已在 `fce74a8` 修好。

### 7.5 完整 rank-2：值类型也量化

上面说的是 `??r` 只量化**行**。完整 rank-2 要问的是：

```text
f : (∀a. a -> a) -> ...          -- 值的 rank-2
```

**先给结论：完整 rank-2 在 SQL 这门语言里基本没有用处，而且有一条健全性
限制使得它比看上去更难。** 论证如下。

#### 7.5.1 rank-2 参数的合法用法

一个 rank-2 参数 `p : ∀r. expr r A` 在函数体内会被实例化**多次**，每次用一个
不同的行。问题：**这多次实例化如何对应到一次调用？**

实测一个关键用例：

```text
f = (p : expr ??r float) =>
  (x & where (p > 1.0)) & leftJoin (y & where (p > 1.0)) (.<id == .>oid)

g = f 1.0        -- ✅ 通过
g = f .amt       -- ❌ 拒绝
```

`f .amt` 被拒是**正确的**，不是缺陷。理由：

> 若 `p = .amt`，则 `p` 在 `x` 体内读 `x.amt`，在 `y` 体内读 `y.amt`——但
> `.amt` 这个**语法**在调用方的作用域里，它读的是调用方的行。一个 rank-2
> 参数必须在**被调用者的**每一处使用中独立成立，不能依赖调用方的上下文。

形式化：rank-2 参数 `∀r. expr r A` 的实例化必须对**所有** `r` 都成立，所以
实参不能引用任何具体的 `r`。这正是 `f .amt` 被拒的形式理由，也正是为什么
`??r` 参数的实际用法永远是：

| 实参形态 | 合法？ | 为什么 |
|---|---|---|
| 字面量（`1.0`） | ✅ | 行自由 |
| 调用方作用域的表达式（`.amt`） | ❌ | 绑定了调用方的行 |
| 函数体内构造的 | ✅ | 与调用方无关 |

**所以 `??r` 的真实用途不是「让参数读不同的列」，而是「让一个行自由的表达式
在体内被用在多个行上」。** 这比它的名字听起来窄得多，也更重要——因为窄的
那一半才是 sound 的。

#### 7.5.2 完整 rank-2 的值类型有什么用

把同样的机制用到值类型上：

```text
f : (∀a. expr r a -> expr r a) -> ...
```

体内 `p` 每次使用取新值类型。合法用法同样要求实参不依赖具体的 `a`：

```text
f (x => x)              -- id：对每个 a 都成立 ✅
f (x => x + 1)          -- 只对 Num a 成立，需要约束 ❌
```

**第一条在 SQL 里没有意义**（恒等函数不需要 rank-2 就能用），**第二条需要
type class**，而 Cagara 的「约束」是阶段约束与重载，不是 type class。

**结论**：完整 rank-2 在当前语言里没有真实用例。真正需要的是**行**的
rank-2，而那已经有了（`??r`）。

#### 7.5.3 高阶 helper：我最初以为这里需要完整 rank-2，实测**不是**

我写下这一节时断言：「高阶 helper 需要完整 rank-2，现在写不出来」：

```text
both = (k : ???) => a => b => ...      -- 我猜这里需要 ∀r. expr r A -> expr r B
```

实测表明这个猜测是错的。`both = k => a => b => (k a) & (k b)` 报的是：

```text
error: infinite type: a type would contain itself (?a -> ?b)
```

**这不是 rank-2 的缺席，是 lambda 参数单态性**——`k` 在体内只能有一个类型，
所以 `k a` 和 `k b` 要求 `a` 与 `b` 同型。这**不需要** rank-2 就能理解：
`k` 是 rank-1 的，`a`/`b` 必须同型。要它成立只需 `a` 和 `b` 同型，而那是
调用方的事，不是量化的位置。

所以高阶 helper **不是**完整 rank-2 的用例。真正需要完整 rank-2 的写法是
参数**本身**多态：

```text
f : (∀a. a -> a) -> ...        -- 传给 f 的函数必须对每个 a 都成立
```

这要求「对每个 `a` 都成立」，而 Cagara 没有 type class，能写的只有恒等
函数——在 SQL 里没有意义（§7.5.2）。

**一个副产物，以及我关于它的一次误判。** 我上一轮说那条
`infinite type: a type would contain itself (?a -> ?b)` 报错了**类别**，理由
是「`k a` 与 `k b` 要求同型，那是普通不匹配」。

**这个判断是错的。** 深究之后发现，这个用例**确实是**无限类型：

```text
both = k => a => (k a) & (k a)
```

`&` 的签名是 `?a -> (?a -> ?b) -> ?b`，所以第二个 `k a` 必须具有
`(第一个 k a 的类型) -> ?b`。同一个表达式被要求既是值又是「该值的函数」，
于是 `?a` 必须包含 `?a -> ?b`——occurrence check 正确触发。

区分点很清楚：

| 写法 | 结果 |
|---|---|
| `f = k => a => k (k a)` | ✅ `(?a -> ?a) -> ?a -> ?a` — 同类型往返 |
| `both = k => a => (k a) & (k a)` | ❌ 无限类型 — 同一表达式是值**和**该值的函数 |
| `both = (k : int -> int) => … (k a) & (k a)` | ❌ 普通不匹配 — 类型已定，不再自引用 |

所以消息的**类别是对的**。真正的缺陷是它不可操作：它展示方程
`(?a -> ?b)`，而那个变量在源码里根本没出现，读者无从知道是哪个子表达式
自指。已改为说明**程序做了什么**：

```text
this expression has no type: `?a -> ?b` would have to contain itself. An
expression cannot be both a value and a function of that value — check for a
value applied to itself (`g g`), or for `&`'s second operand (which must be a
function, `x & f`) being a value
```

**教训**（和主类型那次同类）：一个看起来像缺陷的现象，可能是**正确的检查**
加上**糟糕的措辞**。我第一轮把后者当成前者，差点去改逻辑。先问「这个判断
本身对不对」，再问「消息该怎么说」。

#### 7.5.4 判断：不做完整 rank-2

理由不是做不到，是**理论说明它没有收益**：

1. 唯一需要它的写法（`∀a. a -> a`）在没有 type class 的语言里只能写恒等函数；
2. 行索引的 rank-2 已经覆盖了实际需求（`??r`，移植代码在用）；
3. 成本很高：约束推断需要 level discipline，主类型定理要重证。

**这是本文第一次明确说「不做某件事」**，理由不是「太难」，而是**理论把它
排除了**。这与「先有理论再实现」一致：理论的价值也包括划掉工作。

若将来出现真实用例，按 §7.5.1 的健全性条件设计——参数必须对**每次实例化
独立成立**，这决定了实参位置需要什么样的检查。

#### 7.5.5 但那个漏洞是真的：`??` 曾被允许在值位置

上面讨论「要不要完整 rank-2」时，实测发现了一个**已经存在的漏洞**，与要不要
新功能无关：

```text
apply2 = (f : ??a -> ??a) => x => f x        -- 曾经被接受
apply2 : (??a -> ??a) -> ?a -> ?b
```

`??a` 出现在**函数参数的形参位置**——一个值类型位置——而 `??` 的语义是
「每次使用实例化一个行」。实现无条件把它建成 `Ty::Poly`，而 `Ty::Poly` 的
`kind_of` 是 `Kind::Row`，于是它随后在值类型的位置参与统一，错误推迟到使用处
才暴露（"`??a` cannot unify"）。

**这按定义就是错的**：`??` 只在行位置有意义。已在 `conv` 里修掉——转换器现在
知道自己处在**行位置**还是值位置，因为同一个语法 `?r` 在两个槽里含义不同
（`expr ?r ?a` 一个行、一个值），无法只看文本判断。

| 位置 | 接受 `??`？ |
|---|---|
| `expr ??r A` 的行槽 | ✅ |
| `query ??r` | ✅ |
| `expr ?r ??a` 的值槽 | ❌（报错并指向 `?a`） |
| 函数参数 / 结果 | ❌ |

这条修改在移植代码上**零影响**（0/22 失败，与改前一致），说明它关闭的是一个
从未被合法使用的漏洞，而不是改变了什么行为。

---

## 8. 与实现的对应

| 理论 | 实现 | 一致？ |
|---|---|---|
| §1 kinds | `Kind` + `kind_of` | ✅ |
| §2.1 三槽 | `Ty::Con("expr", [g,r,a])` | ✅ |
| §2.2 无 `Agg` | 已统一 | ✅ |
| §3.1 `mix` 部分 | `Phase::join` | ✅ |
| §3.3 偏序 | `Phase::is_below` | ✅ |
| §3.4 subeffecting | `Place::cap` + `place` | ✅ |
| §4 graded monad | **未显式** | ⚠ 见 §9 |
| §5.2 functor | `coerce` 规则 3/5/10 | ⚠ 分散 |
| §5.3 unit/sub | `coerce` 规则 3/6 | ⚠ 分散 |
| §5.4 SQL 桥 | `coerce` 规则 7 | ✅ |
| §5.5 类 D | `record_expr`/`sortkey`/`winspec` | ⚠ 应为实现细节 |
| §6.4 终止 | 有证明 | ✅ |
| §6.5 主类型 | 未证 | ⚠ |

---

## 9. 本文相对实现提出的要求

按 §0 的分工，这些是**理论对实现的要求**，不是实现现状的描述：

1. **§4 的 graded monad 应该显式**。现在 `mix` 只用于判断 `place`，没有一处
   说「`Expr g r` 是 monad」。

   已检验：`join` 的行为符合预测。`1 + (sum .v)` 在 `select` 里被拒，且
   `mix agg row` 无定义——这正是 `join` 的 grade 规则。

   ~~但**同一个行为给出的消息是错的**：它报告的是 nullability，而不是
   grade。~~ —— **这个判断不对，已更正。** 深查之后：

   - `sum .a` 放在 `select` 里**给出正确的** grade 消息
     （"aggregates belong in `agg`, not `select`"）。
   - `.a + count` 也给出**正确的** grade 消息。
   - 只有 `1 + sum .a` 报 nullability——因为 `sum` 的结果是
     `Expr agg r (maybe int)`，而 `1 + maybe int` **确实**是 nullability 错误。

   所以那不是消息顺序缺陷，而是**同一个表达式有两个独立的错**，先报了其中
   一个。报出的那个是真的。剩下的只是「一次只报一个错」这个一般限制，不是
   grade 特有的问题。

2. **§5 的 11 条应该按 A/B/C/D 重组**。现在它们是一个 `match` 的 11 个分支，
   读者无法分辨哪些是理论、哪些是实现。至少要分组，理想情况是让类 D 消失。

3. ~~**§5.3 的 `Drop` 只在 `const` 成立**，而现在 `is_row_free` 接受
   `row | const | Var`。~~ —— **实测否定了这个要求**，记录在此因为它是本文
   自己的一次错误推导。

   我当时的推理是：「`row` 意味着读了行，所以不该能 drop」。但实测
   `f (count)` 与 `f (rowNumber)` 都**被拒绝**，而不是被错误地接受：

   ```text
   u & select { a = f (count) }       -- 报错：found agg (expr ?a int)
   u & select { a = f (rowNumber) }   -- 报错：found win (expr ?a int)
   ```

   原因：`count` 的行**是**自由的（它不读任何具体列），若只按「行自由」判，
   `agg` 表达式会被当作常量丢掉包装——这是错的。所以 `is_row_free` 里的
   `phase_ok`（只接受 `const | row | Var`）不是冗余，而是必要的那一半。

   正确的表述是：`Drop` 的条件是 **grade 与行同时**表示「不读行」，
   缺一不可。`row` 出现在允许集里是因为 `Expr row ?r A` 中 `?r` 自由时确实
   退化为常量（`year currentDate`），而 `row` grade 表示的是「它可以读一行」，
   不是「它读了某一行」。

4. ~~**§7.4 的 `??r` 理论上多余**。~~ —— **错误，已撤回**。`??r` 是 lambda
   参数位置的 rank-2 行多态，标准 rank-1 HM 给不了；它不是补丁而是实现机制。
   见 §7.4。剩下的只是结果位置的报错消息不可读。

---

## 10. 开放问题

1. ~~**§5.2 的 `Expr` functor 是否保 grade**？~~ —— **已推出**（§4.3）：`map`
   只重写值位置，`g` 与 `r` 是索引，索引不随 `map` 变化。这不是定理，是
   `map` 的类型。实测一致。
2. ~~**§5.3 的 `Drop` 是否需要 `r` 也未知**？若 `r` 已被绑定成空行，
   `Expr const ⟨⟩ A` 与 `A` 也应对等。~~ —— **已判定**（§5.3）：条件是
   **两半**——`g ≤ row` **且** `r` 未被绑定。不是「`r` 为空」。
   一个已把 `r` 绑成具体行的表达式**读**了那一行（即使那行恰好空），来源仍是
   一次读取；而 `r` 未绑定的表达式还没读任何东西。实测：
   `(1 : expr {} int)` 不能当 `int` 用，`(x : expr ?r int)` 可以。
3. **§6.5 的全局主类型**：未证。
4. ~~**§3 的两处 incomparable 是否可进一步归并**？若把 `win` 看作「`agg`
   之后」就能变成链。~~ —— **已判定：不归并**，而且现在能说清为什么，因为
   有一条容易混淆的事实。

   `over` 的签名是

   ```text
   over : winspec ?r -> agg (expr ?r a) -> win (expr ?r a)
   ```

   它是一个**函数**，把 `agg` 变成 `win`。实测：`over { partition = [] } (sum .v)`
   给出 `win`，可以放进 `select`。

   **这条极易被误读成 `agg ≤ win`。它不是。** 判据很干净：

   | 问题 | 对象 | 答案 |
   |---|---|---|
   | `over` 能否消费 `agg` 产生 `win`？ | 函数 | ✅ |
   | 一个 `win` 表达式能否出现在只接受 `agg` 的位置？ | grade | ❌ |

   后者实测为假：

   ```text
   u & agg { x = max (over { partition = [] } (sum .v)) }   -- 拒绝
   ```

   所以 `agg ≰ win`。**一个函数改变了 grade，不蕴含两个 grade 可比。**
   `over` 是与 `sum`、`rowNumber` 同类的构造子，不是偏序的边。

   若把 `win` 放在 `agg` 之上，就必须允许上面那行——而它没有意义：`max` 在
   读一行，`over` 在读一个分区，两者不在同一个求值层。**保持偏序。**
