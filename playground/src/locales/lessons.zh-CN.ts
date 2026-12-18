import type { LessonId, LessonText } from "../lessons";

// 课程正文的简体中文翻译。代码片段仍保存在 src/lessons.ts。

export const zhCNLessons: Record<LessonId, LessonText> = {
  values: {
    navTitle: "查询就是值",
    kicker: "第 01 课 · 基础",
    title: "查询就是一个值",
    body: `
      <p>Cagara 是一门小巧的 <strong>类型化查询语言</strong>，可编译为 SQL。一个文件就是一组定义；每个定义都构造一个值，而 <code>main</code> 就是编译器转换成 SQL 语句的那个值。</p>
      <p>从 <code>values</code> 开始：它是一张逐行写出的表。<code>&amp;</code> 运算符把这张表送入一个阶段：<code>where</code> 保留匹配的行，<code>select</code> 挑选列。不需要拼装 <code>SELECT … FROM</code>——管道<em>本身</em>就是查询。</p>
    `,
    tryIt: `把 <code>8.5</code> 改成 <code>9.2</code>，结果会只剩 Ada。再往 <code>people</code> 里加入 <code>{ id = 4, name = "Edsger", score = 8.7 }</code>，把阈值调低就能让他重新出现。`,
  },
  columns: {
    navTitle: "列会被检查",
    kicker: "第 02 课 · 类型",
    title: "编译器知道你的列",
    body: `
      <p>真实表通过行类型来声明。这个类型标注就是编译器的唯一依据——不需要连接，也不需要检查实时 schema。而且每个阶段都会把行类型继续往后传，所以在任何 SQL 到达数据库之前，<code>.age</code> 就已经对照声明检查过了。</p>
      <p>拼错列名时，Cagara 会指向它，并列出真正存在的列。SQL 和结果面板会随输入实时更新。</p>
    `,
    tryIt: `在 <code>select</code> 记录中，把 <code>age = .age</code> 改成 <code>age = .years</code>。看看编译器报错，然后改回来再运行查询。`,
  },
  pipeline: {
    navTitle: "搭建管道",
    kicker: "第 03 课 · 管道",
    title: "一条查询，多个阶段",
    body: `
      <p><code>&amp;</code> 把右侧的阶段应用到左侧的查询上。每个阶段都是普通函数——<code>where</code> 过滤，<code>select</code> 投影，<code>order</code> 排序，<code>limit</code> 分页——所以阶段可以按阅读顺序组合，查询也可以在任何位置拆分。</p>
      <p>SQL 的具体形态由编译器处理：聚合之后的过滤会变成 <code>HAVING</code>，limit 之后的过滤会变成子查询，等等。你只需要继续用管道思考。</p>
    `,
    tryIt: `交换最后两个阶段，让 <code>&amp; limit 5</code> 排在 <code>&amp; order [desc .amount, asc .order_id]</code> 前面。先选出五行再排序，结果会不一样。`,
  },
  aggregate: {
    navTitle: "分组与聚合",
    kicker: "第 04 课 · 聚合",
    title: "分组必须明确写出",
    body: `
      <p><code>agg</code> 把行归约成分组。每个分组键都要标上 <code>group</code>；其他字段必须是聚合。不需要猜，也不会出现意外未分组的列。</p>
      <p><code>sum</code> 返回的是 <code>maybe float</code>，因为对空行求和得到的是 SQL <code>NULL</code>；而 <code>count</code> 始终是 <code>int</code>。<code>agg</code> 后面的 <code>where</code> 过滤的是分组后的行，因此编译器会生成 <code>HAVING</code>。</p>
    `,
    tryIt: `把 <code>user_id = group .user_id</code> 改成 <code>user_id = .user_id</code>。编译器会拒绝未分组的列。把 <code>group</code> 加回来再继续。`,
  },
  joins: {
    navTitle: "连接两张表",
    kicker: "第 05 课 · 连接",
    title: "说清列属于哪一侧",
    body: `
      <p>在连接条件中，<code>.&lt;x</code> 表示左侧输入的列，<code>.&gt;x</code> 表示右侧输入的列。条件里直接写 <code>.x</code> 会得到有用的错误提示，而不是猜测。</p>
      <p>连接之后，列又变回普通形式。两侧同名的列，左侧保留原名，右侧会加前缀：两张表都有 <code>id</code>，所以当 <code>users</code> 在左边时，订单的 id 就叫 <code>.right_id</code>。</p>
    `,
    tryIt: `删掉 <code>&amp; where (.status == "paid")</code> 再运行。待处理和已退款的订单也会被连接进来。把它加回去，只看已支付订单。`,
  },
  nulls: {
    navTitle: "处理 null",
    kicker: "第 06 课 · Null",
    title: "null 是类型的一部分",
    body: `
      <p>执行 <code>leftJoin</code> 后，右侧的每一列都会变成 <code>maybe</code>。<code>maybe</code> 值不能悄悄加到数字上：编译器会要求你说清楚 <code>NULL</code> 意味着什么。</p>
      <p>这里先把右侧缩小到已支付订单。<code>countOf .user_id</code> 统计真实匹配，对没有匹配的用户返回 <code>0</code>；<code>coalesce 0.0</code> 把空的和变成零。完全没有订单的 Radia 也会出现。</p>
    `,
    tryIt: `把 <code>revenue = coalesce 0.0 (sum .amount)</code> 换成 <code>revenue = (sum .amount) + 1.0</code>。编译器不会允许把数字加到 <code>maybe float</code> 上。`,
  },
  windows: {
    navTitle: "用窗口排名",
    kicker: "第 07 课 · 窗口函数",
    title: "跨行计算，但不合并行",
    body: `
      <p>窗口函数会为每一行读取一组相关的行。用一个 spec 描述窗口——<code>partition</code>、<code>order</code>，可选还有 <code>frame</code>——然后把它当作普通表达式放进 <code>select</code>。</p>
      <p>SQL 在 <code>WHERE</code> 之后才计算窗口函数，所以窗口不能直接出现在过滤条件里。先在一个阶段算出 <code>rn</code>，再在下一阶段过滤这一列。编译器会替你保证这个顺序。</p>
    `,
    tryIt: `把窗口的 <code>order</code> 从 <code>[desc .created_at, desc .id]</code> 改成 <code>[asc .created_at, asc .id]</code>。现在保留的是每个用户最早的两笔订单，而不是最新的两笔。`,
  },
  report: {
    navTitle: "交付报告",
    kicker: "第 08 课 · 融会贯通",
    title: "把学过的内容汇成一份报告",
    body: `
      <p>定义可以复用：<code>paid</code> 只过滤一次，<code>summary</code> 按用户聚合它。再用 <code>leftJoin</code> 把这份汇总连接到 <code>users</code>，每个用户都会恰好占一行，即使没有已支付订单。</p>
      <p>接着 <code>coalesce</code> 去掉外连接产生的 null，<code>rank</code> 按收入给客户排名。按 <strong>运行</strong>，在所选的页内数据库（DuckDB 或 PGlite）中执行这份报告：十位客户，一张排行榜。</p>
    `,
    tryIt: `把 <code>leftJoin</code> 改成 <code>innerJoin</code>。没有已支付订单的客户会消失。改回 <code>leftJoin</code> 就能再次看到全部十位。`,
  },
};
