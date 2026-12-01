# Cagara 的 effect 演算

> 本文是**定义**。它先给出 Cagara 类型系统的形式结构，然后问实现是否是它的
> 一个模型。与 `TYPE-SYSTEM-SPEC.md` 的分工：那份描述**实现**如何工作，
> 本文描述**它应该是什么**。两者不一致时本文优先，分歧清单在
> `TYPE-SYSTEM-SPEC.md` §13。
>
> | 文档 | 回答的问题 |
> |---|---|
> | 本文 | 这个类型系统**是**什么？ |
> | `TYPE-SYSTEM-SPEC.md` | 实现**如何**做到它？ |
> | `CORE-CALCULUS-V2.md` | 为什么是**这样**而不是那样？（论证与实测） |
>
> §11 记录本文在写作中被**推翻**的判断。它们不属于定义，但删掉会让人重犯
> 同样的错。

---

## 0. 一句话

**HM + 行多态 + 一个 applicative 的 effect 索引。**

- **行**是记录类型，用 row polymorphism（PureScript 式）扩展；
- **grade** 是 `Phase`，说明表达式在查询的哪个位置可用；
- 约束系统是 HM 的 qualified type，不是额外的类型层；
- `Expr` 是对 grade 与行双索引的 applicative functor；`Query` 用行做索引。
- `&` 是**函数应用**（`x & f = f x`），不是 bind（§4.6）。

`coerce` 的 11 条隐式转换是**四类本质不同**的东西混在一张表里（§5）。分开
之后它们各归其位：一个函子、一条 subeffecting、一条 SQL 语义桥、一组实现细节。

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

`Phase` 是 kind 而不是类型：它在 `Expr` 里做**索引**，不能作为值出现。一个
grade 不是这个语言里的一等对象，就像 `IO` 里没有值表示"我已经执行过了"。

---

## 2. 类型

```text
A, B ::= int | float | string | bool | date | timestamp
       | decimal p s                  p, s ∈ Nat
       | maybe A | list A
       | Expr g r A                   g : Phase, r : Row
       | Query r                      r : Row
       | A -> B

r, s ::= ⟨⟩
       | ⟨l₁:A₁, …, lₙ:Aₙ | r⟩
       | merge r s                    右胜覆盖
       | joinOverlay r s              连接输出：重名者右侧改名
       | mapValue w r                 w : ValueMap
       | removeKey k r                k : Sym
```

### 2.1 `Expr g r A` 是三个正交的索引

```text
Expr : Phase → Row → Type → Type
```

| 槽 | 含义 | 谁决定它 |
|---|---|---|
| `g` | 在哪个阶段求值 | 它被用在哪里（`select` / `agg` / …） |
| `r` | 读哪个行 | 它引用哪些列 |
| `A` | 产生什么值 | 它的操作 |

**`g` 与 `r` 正交**：`g` 说「何时」，`r` 说「读什么」。合并成一个索引会失去
「`select` 里同一行、不同 grade」的能力。

**`agg` / `win` 不是类型**：不存在 `Agg A`。一个聚合就是 `Expr agg r A`。

---

## 3. Grade：效应系统

### 3.1 从效应看

| grade | 含义 | 读了什么 |
|---|---|---|
| `const` | 不读行 | 字面量 |
| `row` | 读一行 | `.col` |
| `agg` | 读一整组 | `sum .v` |
| `win` | 读一个分区 | `over … count` |

这与 effect system 里「这个计算会做哪些效应」同构，只是效应是**阶段**。

### 3.2 组合是效应的并

```text
mix : Phase → Phase → Phase ⇀ Phase
```

**它为什么是部分的？** 不是「没定义」，是**两个效应不能同时发生**：

| 不可组合 | 原因 |
|---|---|
| `row ⊔ agg` | 聚合消费整组，行表达式读单行 |
| `agg ⊔ win` | 窗口在**已存在的**行分区上算；聚合正在产生那些行 |

这两条是**语义**的，不是语法限制。`mix` 是部分函数不是缺陷。

### 3.3 部分函数 ⟺ 偏序

**命题 3.1**：`mix` 是偏序 `≤` 的部分最小上界。

```
          win
           │
          row        agg
           ╲        ╱
           const
```

`const ≤ row ≤ win`、`const ≤ agg`。**证明**：逐格验证 16 格；`const` 是单位元
给自反与底；`mix p q = q ∧ mix q p = p` 只在 `p = q` 时成立，给反对称；结合律
逐格验证。∎

**没有唯一极大元**：`agg` 与 `win` 都极大。这是两处 undefined join 的等价说法。

**一个常见的误读**：`over : winspec ?r -> agg (expr ?r a) -> win (expr ?r a)` 是
把 `agg` 变成 `win` 的**函数**，不是 `agg ≤ win` 的边。判据见 §10。

### 3.4 subeffecting 是唯一的 grade 规则

**(Sub)**：`g ≤ g'` 时 `Expr g r A ⟹ Expr g' r A`。

直觉：不读行的表达式放在需要读行的位置也合法；读行的表达式用在 `win` 位置
也合法（窗口的分区键就是行表达式）。

所有「这个位置接受哪些 grade」都是它的特例：

| 位置 | `cap` | 接受 |
|---|---|---|
| `where` / 键 / join 谓词 | `row` | `{const, row}` |
| `select` | `win` | `{const, row, win}` |
| `agg` | `agg` | `{const, agg}` |

`row` 位置不接受 `agg` 是因为 `agg ≰ row`，不是另一条规则。§5 那张 11 条表的
8 个 `place` 分支就是 (Sub) 的 20 个实例。

---

## 4. `Expr` 是 **applicative**，不是 monad

### 4.1 为什么不是 monad

一个 monad 需要

```text
join : Expr g r (Expr g' r A) → Expr (mix g g') r A
```

它的**值槽里装着另一个 `Expr`**。Cagara 里这做不到，实测：

```text
q : query { x = expr ?r int } = u & select { x = .a }
-- error: field `x`: type mismatch: expected expr ?r int, found int
```

`Expr` 的值槽只装**标量值**（`int`、`float`、`string`、…、`decimal`），不装
`Expr`、不装 `row`。所以 `join` 这个类型构造不出来，**monad 没有居民**。

**一条曾经写在这里的过强主张，已撤回**：本文早期版本把 `Expr` 称作 graded
monad，并说 `join` 的 grade `mix g g'` 是「`agg` 里不能有行表达式」的形式
来源。那个结论**是对的**（`mix agg row` 无定义），但它来自 (Sub) 与 (App)，
不需要 `join` 存在。把不需要的结构当基础是过度形式化。

### 4.2 正确的结构：pointwise 组合

`Expr` 是 **applicative functor**：每个操作数都能依赖环境，但**计算的形状**
不依赖读到的值。这比 monad 弱，而它恰好够用——算术、比较、标量函数调用、
投影记录都是 pointwise 的。

```text
(App)  op : (A, B) → C
       x : Expr p r A     y : Expr q r B     mix p q 有定义
       ─────────────────────────────────────────────────────
       op(x, y) : Expr (mix p q) r C
```

**重复的 `r` 做了全部工作**：两个操作数必须读**同一个**行。这不是限制，是
语义——一个表达式在一个行上求值（§4.4）。

`Expr` 对值索引是函子：

```text
map : (A → B) → Expr g r A → Expr g r B
```

`g` 与 `r` 是索引，函子不能改变自己的索引。所以「类 A 保 grade」不是定理，
是 `map` 的类型。

### 4.3 三个操作必须分开

「lifting」这个词掩盖了三件不同的事：

| 操作 | 例子 | 规则 |
|---|---|---|
| **引入列读取** | `.amount` | 合成一个带**开放行要求**的表达式，不插入隐式 lambda |
| **嵌入字面量** | `.status == "paid"` 里的 `"paid"` | 在需要标量表达式处，以 `const` grade 嵌入一个 SQL 值 |
| **pointwise 组合** | `.price * .quantity` | 解标量操作，共享行，复合 grade |

**不要**加「`f x` 类型检查失败就试试把 `f` 提升到 `x` 上」这种兜底。`upper`
收 `expr`、`sum` 收表达式并**改变** phase、`where` 收表达式**造出**一个查询
阶段——三者形状相似但意义不同。兜底会让重载消解去猜程序员想用哪个语言构造。

### 4.4 `map` 保 grade 是推出来的（`map` 的类型）

`coerce` 的类 A（`A ⟹ B` 给出 `Expr g r A ⟹ Expr g r B`）看似独立规则，
其实是**函子律**：

```text
map f (pure a) = pure (f a)
map f (join e)  = join (map (map f) e)
```

`g` 在两边逐字相同，因为 `map` 只重写**值**位置。值位置是函子的参数，
`g` 与 `r` 是索引——**函子不能改变自己的索引**。

所以「类 A 保 grade」不是定理，是 `map` 的类型。

### 4.5 `r` 是 Reader 环境

判据：

```text
u & select { x = .a + .b }        -- 同一个查询的两列：可以
u & select { x = .a + v.b }       -- 两个查询的列：不行
```

若 `r` 记录「读过哪些行」，后者应能按并集复合。它不行，所以 `r` 是**单一
环境**：一个表达式在**恰好一个**行上求值。这就是 (App) 里两个操作数共享
同一个 `r` 的理由。

**但也仅止于此**：这不是普通 Reader monad——那里的 `local` 能换环境，这里
不能。

**`maybe` 属于值索引，不属于环境**：一个**缺失的列**是 schema 错误，一个
**存在但为 NULL 的列**是值。Reader 的 lift 绝不替用户选 null 策略。

### 4.6 `&` 是 application，不是 bind

`prelude/core.cagara`：

```text
_&_ : ?a -> (?a -> ?b) -> ?b = x => f => f x
```

**这不是 `bind`**，是 application。判据：`&` 对**任何**值都成立，而 bind 要求
第一个参数是 `Query`：

```text
q = 1 & (x => x + 1)              -- 通过；bind 做不到
```

流水线之所以复合，是因为一个阶段的**输出 schema 与下一个阶段的输入 schema
相同**——`where`、`select` 以及「投影掉的字段在下游不可用」都由这一条解释，
不需要 monad。

**一条曾经写在这里的主张，已撤回**：早期版本称 `Query` 是 indexed monad、
`&` 是它的 bind 的糖。`&` 的签名否定了后半句。

**接合点仍然成立**（只是不需要 monad 的语言）：

```text
select : Query r → Expr row r (Row s) → Query s
```

`Expr win` 也能给 `select`（因为 `row ≤ win`）；`Expr agg` 不能（`agg ≰ row`）。

---

## 5. 隐式转换：四类

原表的问题不是「规则多」，是**四种不同范畴的东西混在一起**。

### 5.1 分类

| 类 | 是什么 | 规则 |
|---|---|---|
| **A** | `Expr` 对值是 functor | `A ⟹ B` 给出 `Expr g r A ⟹ Expr g r B`；`list`/`maybe` 同 |
| **B** | unit 与 subeffecting | `A ⟹ Expr const r A`；`g ≤ g'`；以及 `const` 时的逆 |
| **C** | SQL 三值逻辑桥 | `Expr row (join r s) (maybe bool) ⟹ Expr row (join r s) bool` |
| **D** | 实现机制（`record_expr` 除外） | `sortkey`、`winspec`、兜底 |

11 条 → 4 类。原 #3 与 #5 是**同一条**：`list a` 只是值，`list a ⟹ Expr g r (list a)`
就是 (Unit) 作用在 `list` 上。原 #6 是 B 的逆。

### 5.2 类 A：函子

`Expr` 对**值索引**是 functor，且保 grade（§4.2）。这解释了 `1 + 2.5` 得
`float`：两个 `Expr g r` 的数值类型被提升到共同上界。

**边界**：`Expr` 的参数是**值**，所以不接受函数（`A -> B` 不是 SQL 值）。
这是范畴的边界，不是限制。

### 5.3 类 B：unit、(Sub)、逆

```text
──────────────  (Unit)
A ⟹ Expr const r A

g ≤ g'
──────────────────  (Sub)
Expr g r A ⟹ Expr g' r A
```

一起给出「字面量可用在任何位置」：先 (Unit) 升到 `const`，再 (Sub) 升到任意 grade。

**逆规则 (Drop)**：

```text
──────────────────────────  (Drop)
Expr g r A ⟹ A     若 g ≤ row 且 r 尚未绑定
```

**条件不是 `g = const`，是「不读行」。两半缺一不可**：

| 情形 | `g` | `r` | 可 Drop？ |
|---|---|---|---|
| `1 + 1` | `const` | 未绑定 | ✅ |
| `yearOfDate currentDate` | `row` | 未绑定 | ✅ |
| `.a` | `row` | `{ a = int }` | ❌ 读了行 |
| `sum .v` | `agg` | 未绑定 | ❌ 不是值 |

只看 `g` 会放行 `sum .v`（它的 `g` 是 `agg`，被第一半挡）；只看 `r` 会放行
`.a`（它的 `r` 已绑定，被第二半挡）。

**`r` 的条件是「尚未绑定」，不是「为空」**：一个已把 `r` 绑成具体行的表达式
**读**了那一行（即使那行恰好空），来源仍是一次读取。实测：
`(1 : expr {} int)` 不能当 `int` 用，`(x : expr ?r int)` 可以。

**这条曾经在一条路径上失守**（§11.2）。

### 5.4 类 C：SQL 三值逻辑桥

```text
Expr row (join r s) (maybe bool)
────────────────────────────────
Expr row (join r s) bool
```

**值不变，只放宽类型**。SQL 自己说 `NULL = anything` 永不为真，所以这个放宽
在语义上**正确**；不放宽则三表 left join 无法写。替代方案 `?? 0` 生成
`COALESCE(key, 0)`，把 NULL 扩展行匹配到真 key=0 的行——**错误的语义**。

这是唯一一条「类型系统比底层逻辑松」的规则，所以它是**定理**而非约定。

### 5.5 类 D：实现机制，但有一部分不是

**判据**：若换一种实现，这条还需要吗？(Unit)/(Sub)/SQL 桥需要。

按这条判据，类 D 里的四样东西**分成两种**，而它们曾被混为一谈：

| 东西 | 携带类型信息？ | 判断 |
|---|---|---|
| `sortkey`、`winspec` | 否，是语法入口 | 不是类型规则（但删它不划算） |
| 兜底 `unify` | 否，是默认行为 | 不是规则 |
| `record_expr` | **是**（两个行） | **是类型规则**，见下 |

#### 5.5.1 `record_expr` 携带的信息是真实的

`record_expr(g, r, fields, out)` 有**两个行**。这不是实现的冗余，因为

```text
select : expr ?r (row ?s) -> query ?r -> query ?s
```

`select` 的**输入是一个字段表达式记录**，**输出是一个值记录**，而它们是
**不同的行**。实测：

```text
u : query { a = int } = table "s" "u"
q = u & select { x = .a }
```

签名 `expr ?r (row ?s)` 里的 `?s` 是**输出行** `{ x = int }`。而参数字面量
`{ x = .a }` 的实际类型是**字段表达式记录** `{ x = expr { a = int } int }`。

两个行**不同**，而且实测可以证明：`select` 的签名写 `row { x = int }` 时
字面量 `{ x = .a }` 被接受；写 `row { x = expr … int }` 时被**拒绝**
（"expected int, found expr …"）。所以 `?s` 命名的是输出行，不是字段记录。

第三个槽存的正是字段记录本身：它在签名解析时是 `fresh_row()`，随后由
`coerce` 把参数的实际类型写进去。

**两者的关系是确定的，不是独立的**：`output = strip_expr(fields)`，即把每个
字段的 `expr g r _` 去掉。所以第四槽**可以由第三槽算出**，它是冗余的。

那为什么保留？因为签名 `expr ?r (row ?s)` 里 `?s` 是**写出来的**，用户要能
命名输出行；而字段记录是**推断出来的**，由参数字面量决定。两个方向的约束都
需要，而 `coerce` 分别处理它们。**合并成一个槽会让签名无法表达输出行**。

所以 `record_expr` 不是「槽位协调」，它是 `select` 的类型里**本来就有的两个
索引**。理论上它该有一个自己的构造子，名字叫什么都行。

**说它是「实现细节」是错的**，这里更正 §9 曾经的要求。

#### 5.5.2 真正该消失的只有那两样

`sortkey` 与 `winspec` 是**语法入口**：它们让「排序键必须写方向」和
「窗口规格必须是一个记录」这两条*语法*约束能被报出来。它们的类型信息为零。

按判据它们应该消失——但代价是把这两条错误检查移到别处。**收益很小，所以不做**：
判定它们「不是类型规则」是准确的，删掉它们的工程价值不足以抵消风险。

**结论**：类 D 从「四样都该消失」缩小到「两样不是类型规则、两样是实现选择」。
`record_expr` 保留并应当升格（§9）。

---

## 6. 约束：HM 的 qualified type

### 6.1 为什么 HM 不够

`select { x = .a }` 的输出行由字段表达式决定；字段名决定输出行的**标签**。
类型箭头说不出「标签由字段名决定」。

### 6.2 解法

```text
σ ::= ∀a. C a => τ
```

与 `show :: Show a => a -> String` 同构。**关键**：`Scheme` 同时携带 `τ` 与
`C`，实例化时一起替换。所以「延迟约束」不是丢弃，是**随经量化**。

13 种 `Cons`，每种都是「某个阶段的类型规则需要知道、但推断时还不知道的东西」。

### 6.3 求解

```text
solve : 循环
  每个 pending c:  step(c) ∈ {Solved, Wait, Fail}
  无 Solved → 返回（不动点）
```

**命题 6.1**：`solve` 终止。

**证明**：测度是 `|pending|`。全部 13 个 `step_*` 都不推入新约束（枚举函数体：
`pending.push` 出现 0 次），所以每轮要么少一个，要么直接返回。∎

**这个证明依赖一个架构决定**：约束由推断期一次生成完毕，求解器只消除。若将来
某个 `step_*` 需要生成约束，证明必须重做。

### 6.4 主类型

**命题 6.2**：限定词不破坏主类型——`generalize` 与 `instantiate` 同时作用于
`τ` 和 `C`。这是标准的（Wright 1995 的 coherence 适用）。

**未证**：全局唯一主类型。实测无例外，但没有做 Wright 的证明。

### 6.5 完备性

**问题**：「求解器是否漏解」在定义含糊时无法回答。先把三种结果分开：

| 结果 | 含义 | 是不是失败 |
|---|---|---|
| `Solved` | 约束定了 | — |
| `Wait` | 还缺信息，**留下** | **不是**：约束进 scheme，使用处再解 |
| `Fail` | 无解 | 是 |

所以唯一值得主张的完备性是：

> **`Fail` 不会给在有解的地方。**

**这条可以检查**，因为它是**代码形状**的性质，不是求解器算出什么：每个
`step_*` 只有在操作数**不再可能变化**时才能失败。

**已逐条核对 13 个**：12 个在 `Err` 旁有 `Wait` 出口（`step_ascribe` 从不
失败），每处 `Err` 都在确立「操作数已终局」的守卫之后。

**关键不是计数，是模式**：`Wait` 与 `Fail` 的分界**正好是 §3 的「中性项何时
不再可归约」**——标签未知/行开放时项还能归约，只能等；两者都定了才是终局。
**求解器的归约纪律本身就是它完备的理由**，不需要单独论证。

**未证**：「不存在有解却 `Fail` 的约束集」。定向搜索未找到反例，但没做证明。

---

## 7. 行：map 上的封闭函数集

### 7.1 四个函数

`Row` 就是 `Label ⇀ Type` 的有限表示。

| 函数 | 语义 | 重名时 |
|---|---|---|
| `merge r s` | 并集，右侧覆盖 | 左侧那列**消失** |
| `joinOverlay r s` | 并集，两侧都留 | 冲突者右侧改名 `right_<l>` |
| `mapValue w r` | 每字段套 `w` | — |
| `removeKey k r` | 去掉 `k` | — |

**只有 `joinOverlay` 是连接的输出。** 两者**都不是**交换的：

```text
merge {id=int} {id=string} = {id=string}     -- 右侧胜
merge {id=string} {id=int} = {id=int}        -- 顺序改变结果
```

`update` 要的是覆盖，`join` 要的是不丢列。用 `merge` 写 `join` 的签名，重名列
会在用户不知情时丢失。`removeKey` 才是顺序无关的（`k ≠ j` 时）。

### 7.2 中性项

```text
Neutral ::= stuck(op, [args])
```

**一个形状，不是每种操作一个**。函数应用到未知是中性项；操作数已知即归约。
这与 λ 演算的弱头范式同构。

### 7.3 行多态与 `??r`

标准 row polymorphism：`∀r. Query ⟨a | r⟩ -> …`。

**HM 给不了什么**：概括发生在 `let`，不在 `λ`。

```text
two = (p : expr ?r date) => (x & where (.d == p)) & leftJoin (y & where (.d == p)) …
-- error: no column `id`                                ← 标准 HM，正确行为
two = (p : expr ??r date) => …                          ← 通过
```

`p` 是 lambda 参数，体内**单态**：第一次使用绑定 `?r` 成 `x` 的行，第二次要求
`y` 有同一行。要接受它，参数必须 **rank-2** 量化：

```text
two : (∀r. expr r date -> …) -> …
```

**`??r` 就是这个 rank-2 的手写形式**：`Ty::Poly` 永不统一，每次使用换新变量。

**它只对行做 rank-2**：`(p : expr ??r date)` 不能一处当 `date`、另一处当
`string`。值类型不量化。

**结果位置不是的缺乏，是无意义**：`??r` 的机制是「每个**使用**换新变量」，
结果位置没有"使用"可言。结果位置要 rank-2 需的是 `∀r. expr r A -> expr r A`
（同一个变量往返），那是另一种量化。

**`??` 只在行位置有意义**（§11.3）。

### 7.4 不做完整 rank-2

**结论**：完整 rank-2 在这门语言里没有收益。理由不是做不到：

1. rank-2 参数必须对**每次**实例化独立成立，所以实参不能依赖调用方的行。
   实测：`f 1.0` 通过，`f .amt` 拒绝——后者绑定调用方的行。
   **所以 `??r` 的真实用途是「让行自由的表达式服务多个行」，比名字窄。**
2. 同样的条件套到**值类型**上，能写的只剩 `∀a. a -> a`（恒等函数），因为别的
   都需要 type class，而 Cagara 没有。恒等函数在 SQL 没有意义。
3. 成本高：约束推断要 level discipline，主类型定理要重证。

**理论的价值包括划掉工作。** 若将来有真实用例，按第 1 条设计。

---

## 8. 与实现的对应

| 理论 | 实现 | 一致？ |
|---|---|---|
| §1 kinds | `Kind` + `kind_of` | ✅ |
| §2 三槽 | `Ty::Con("expr", [g,r,a])` | ✅ |
| §3.1 `mix` | `Phase::join` | ✅ |
| §3.3 偏序 | `Phase::is_below` | ✅ |
| §3.4 (Sub) | `Place::cap` + `place` | ✅ |
| §4 applicative | 无显式 join | ✅ 不需要显式 |
| §5.2 函子 | `coerce_value` | ✅ 已分组 |
| §5.3 (Drop) | `coerce_value` + `is_row_free` | ✅ 已分组 |
| §5.4 SQL 桥 | `coerce` | ✅ |
| §5.5 类 D | `sortkey`/`winspec` | ⚠ 不是类型规则 |
| §5.5.1 两个行 | `record_expr` 四槽 | ✅ 承载真实信息 |
| §6.3 终止 | 有证明 | ✅ |
| §6.4 主类型 | 未证 | ⚠ |
| §6.5 完备性 | 不变式已核对 | ⚠ 未证 |

---

## 9. 理论对实现的要求

1. ~~**§4 的 graded monad 应该显式**。~~ —— **要求已撤回**（§11.7）：
   `Expr` 的 `join` 没有居民，它不是 monad。
2. ~~**§5 的 11 条应该按 A/B/C/D 重组**。~~ —— **已完成**。`coerce` 现在是
   四个函数的分派，每个函数对应一类：

   | 函数 | 类 | 内容 |
   |---|---|---|
   | `coerce_record_slot` | D | `record_expr` 槽位（必须最先） |
   | `coerce_value` | A, B | 函子、unit、(Drop) |
   | `coerce_sql_bridge` | C | SQL 三值逻辑 |
   | `coerce_stage_entry` | D | `sortkey`、`winspec` |

   顺序仍是规则的一部分（record 槽位必须先于值规则），但现在它是**四个具名
   调用**，读的人不必从 match 分支的顺序推断优先级。
3. ~~**§5.5 的类 D 应该消失**。~~ —— **只对 `sortkey`/`winspec` 成立**。
   `record_expr` 携带两个**不同的行**（字段表达式 vs 输出值），那是
   `select` 的类型里本来就有的信息，不是实现冗余。见 §5.5.1。
   它应当**升格**为一个有名字的构造子，而不是消失。

---

## 10. 开放问题

1. **§6.4 全局唯一主类型**：未证。需要 Wright coherence 或 qualified type
   entailment。
2. **§6.5 完备性的另一半**：「不存在有解却 `Fail` 的约束集」未证。
3. **§1 的 `KeyMap` 是否应合并进 `ValueMap`**？两者都是「对行的逐列变换」，
   区别只在作用在**名字**还是**类型**上。合并会少一个 kind，但会让
   `mapValue` 与 `prefix` 共享一个类型，而它们的语义不同（一个改类型、
   一个改名字）。**倾向不合并**，但未论证。

---

## 11. 被推翻的判断

本文在写作中被推翻的结论。它们不属于定义，但删掉会让人重犯同样的错。
**共同教训**：一个看起来像缺陷的现象，可能是**正确的检查**加上**糟糕的措辞**。

### 11.1 `default_lits` 破坏了主类型 —— 错

曾断言 `default_lits` 放弃了主类型，反例是 `d : decimal 10 2 = k`（其中
`k = 1`）报错。

报错是真的，诊断是错的。原因是 (Drop) 的实现缺陷（§11.2）。修好后例子通过。
`k = 1` 打印成 `int` 是因为**无上下文时**默认成 `int`，但 `Cons::Lit` 随
scheme 传播，使用处重新判定——同一个 `k` 能服务 `int`、`float`、`decimal`。

### 11.2 (Drop) 只需要 grade 条件 —— 错

曾断言 `is_row_free` 接受 `row` 是缺陷，`row` 意味着读了行。

实测否定：`f (count)` 与 `f (rowNumber)` 都**被拒绝**——它们的行是自由的，
但不是常量。正是 grade 那一半挡住了它们。**两半缺一不可。**

**顺带发现的真漏洞**：(Drop) 有**两条**擦除路径，只有一条检查了条件。

| 路径 | 类型由谁定 | 当时 |
|---|---|---|
| `coerce`（实参到形参） | 上下文 | ✅ 检查了 |
| **标注** `(e : ty)` | 标注本身 | ❌ **没检查** |

```text
u : query { a = int } = table "s" "u"
g = (x : expr { a = int } int) => (x : int)
main : query { v = int } = u & select { v = g .a }
-- 类型说 v = int，SQL 却读 a：
SELECT a AS v FROM s.u;
```

**值依赖行，类型说它不依赖**——soundness 漏洞。已修，并给出两条出路
（用 `expr ?r t` 保留行，或写成 `select` 字段）。

`select` 里的 `(.a : int)` **不受影响**：那里标注走 check 路径，返回的是
expected 类型，结果仍是 `expr`，什么都没擦除。**常见的写法恰好是合法的那个，
这就是漏洞存活的原因。**

### 11.3 `??r` 理论上多余 —— 错

曾断言标准 row poly 应能替代 `??r`，它只是实现没跟上。

错在把 **HM 的 lambda 参数单态性**当成了实现缺陷。它恰恰是 HM 的定义性质。
`??r` 是 rank-2 的实现方式（§7.3），不是补丁。

**顺带发现的真漏洞**：`??` 曾在**值位置**被接受：

```text
apply2 = (f : ??a -> ??a) => x => f x     -- 曾经通过
apply2 : (??a -> ??a) -> ?a -> ?b         -- 语义错误
```

它建了个 `kind_of = Kind::Row` 的 `Poly`，然后拿去和值类型统一。已修：转换器
现在知道自己处在行位置还是值位置（同一语法 `?r` 在两个槽含义不同，只看文本
无法判断）。移植代码零影响，说明关闭的是从未被合法使用的漏洞。

### 11.4 那个 `infinite type` 报错了类别 —— 错

曾断言 `(k a) & (k a)` 是普通不匹配，「infinite type」报错了。

**它确实是无限类型**：`&` 是 `?a -> (?a -> ?b) -> ?b`，第二个 `k a` 必须具有
`(第一个 k a 的类型) -> ?b`，于是 `?a` 必须包含 `?a -> ?b`。

| 写法 | 结果 |
|---|---|
| `k => a => k (k a)` | ✅ `(?a -> ?a) -> ?a -> ?a` — 同类型往返 |
| `k => a => (k a) & (k a)` | ❌ 无限类型 |

类别是对的。缺陷是消息不可操作：它展示方程 `(?a -> ?b)`，而那个变量在源码里
没出现。已改为说明**程序做了什么**：

```text
this expression has no type: … An expression cannot be both a value and a
function of that value — check for a value applied to itself (`g g`), or for
`&`'s second operand (which must be a function, `x & f`) being a value
```

### 11.5 `1 + sum .a` 是消息顺序缺陷 —— 错

曾断言 nullability 掩蔽了 grade 错误。

实测：`sum .a` 在 `select` 里给出**正确的** grade 消息；`.a + count` 也是；
只有 `1 + sum .a` 报 nullability——因为 `sum` 返回 `maybe int`，而
`1 + maybe int` **确实**是 nullability 错误。**两个独立的错，报了一个。**

### 11.6 `record_expr` 是实现细节 —— 错

曾断言类 D 里的 `record_expr` 是「槽位协调」，理论上该消失。

错。它有**两个行**，而 `select` 的输入（字段表达式记录）与输出（值记录）
**本来就不一样**。实测：`select` 的签名写 `row { x = int }` 时 `{ x = .a }`
被接受，写 `row { x = expr … int }` 时被拒绝——`?s` 命名的是输出行。

合并两槽会让「字段的表达式类型」与「结果的值类型」变成同一个类型。
所以 `record_expr` 携带真实信息，应当**升格**而非删除。见 §5.5.1。

**这个错误与 11.2 同类**：把「我还没看出它为什么必要」当成了「它不必要」。

### 11.7 `Expr` 是 graded monad —— 过强

曾把 `Expr` 称作 graded monad，并用 `join` 的 grade `mix g g'` 解释「`agg` 里
不能有行表达式」。

**结论对，结构错。** 一个 monad 需要 `join : Expr g r (Expr g' r A) → …`，它的
值槽里要装另一个 `Expr`。实测装不了：

```text
q : query { x = expr ?r int } = u & select { x = .a }
-- error: expected expr ?r int, found int
```

`Expr` 的值槽只装标量。所以这个构造没有居民。正确的结构是 **applicative**
（§4.2），而「`agg` 里不能有行表达式」来自 `mix agg row` 无定义，不需要
`join` 存在。

**教训**：把一个不需要的结构当作基础是过度形式化。它让文档看起来更理论化，
实际却引入了一个没有实例的定义。

### 11.8 `&` 是 bind —— 错

曾称 `Query` 是 indexed monad、`&` 是它的 bind 的糖。

`&` 的签名是 `?a -> (?a -> ?b) -> ?b = x => f => f x`——**application**。
判据：`1 & (x => x + 1)` 通过，bind 要求第一个参数是 `Query`。

流水线复合靠的是「输出 schema 与下一阶段的输入 schema 相同」，不需要 monad。

### 11.9 高阶 helper 需要完整 rank-2 —— 错

曾断言 `both = k => a => b => (k a) & (k b)` 需要 rank-2。

实际是 lambda 参数单态性：`k` 体内只能有一个类型，所以 `a`/`b` 必须同型。
rank-1 HM 的应有行为，与 rank-2 无关。
