import type { LessonId, LessonText } from "../lessons";

// レッスン本文の日本語訳。コード片は src/lessons.ts にあります。

export const jaLessons: Record<LessonId, LessonText> = {
  values: {
    navTitle: "クエリは値",
    kicker: "レッスン 01 · 基本",
    title: "クエリはただの値",
    body: `
      <p>Cagara は SQL にコンパイルされる小さな<strong>型付きクエリ言語</strong>です。ファイルは定義の集まりで、各定義が値を作り、コンパイラは <code>main</code> という値を 1 つの文に変換します。</p>
      <p><code>values</code> から始めましょう。行を一つずつ書いた表です。<code>&amp;</code> 演算子はその表をステージに渡します。<code>where</code> は一致する行を残し、<code>select</code> は列を選びます。<code>SELECT … FROM</code> を組み立てる必要はありません——パイプライン<em>そのもの</em>がクエリです。</p>
    `,
    tryIt: `<code>8.5</code> を <code>9.2</code> に変えると、結果は Ada だけになります。次に <code>people</code> へ <code>{ id = 4, name = "Edsger", score = 8.7 }</code> を追加し、しきい値を下げると彼が戻ってきます。`,
  },
  columns: {
    navTitle: "列は検査される",
    kicker: "レッスン 02 · 型",
    title: "コンパイラは列を知っている",
    body: `
      <p>実際のテーブルは行型とともに宣言します。この型注釈がコンパイラのよりどころです——接続も、ライブなスキーマ検査も不要です。どのステージも行型を引き継ぐので、SQL がデータベースに届く前に <code>.age</code> が宣言と照合されます。</p>
      <p>列名を打ち間違えると、Cagara はその場所を指し、実際に存在する列を一覧します。SQL と結果のパネルは入力に合わせて更新されます。</p>
    `,
    tryIt: `<code>select</code> のレコードで、<code>age = .age</code> を <code>age = .years</code> に変えてください。コンパイラのエラーを読んでから元に戻し、再び実行します。`,
  },
  pipeline: {
    navTitle: "パイプラインを組む",
    kicker: "レッスン 03 · パイプライン",
    title: "1 つのクエリ、積み重なるステージ",
    body: `
      <p><code>&amp;</code> は右側のステージを左側のクエリに適用します。各ステージは普通の関数です——<code>where</code> は絞り込み、<code>select</code> は射影、<code>order</code> は並べ替え、<code>limit</code> はページ送り——なのでステージは読む順に組み合わせられ、クエリはどこでも分割できます。</p>
      <p>SQL の形はコンパイラが扱います：集約の後の絞り込みは <code>HAVING</code> になり、limit の後の絞り込みはサブクエリになります。あなたはパイプラインのまま考え続けられます。</p>
    `,
    tryIt: `最後の 2 つのステージを入れ替え、<code>&amp; limit 5</code> を <code>&amp; order [desc .amount, asc .order_id]</code> より前にしてください。先に 5 行が選ばれ、それから並べ替えられます——答えが変わります。`,
  },
  aggregate: {
    navTitle: "グループ化と集約",
    kicker: "レッスン 04 · 集約",
    title: "グループ化は明示的に",
    body: `
      <p><code>agg</code> は行をグループにまとめます。グループ化のキーには <code>group</code> を付け、それ以外のフィールドは集約でなければなりません。推測も、うっかりグループ化し忘れた列もありません。</p>
      <p><code>sum</code> は <code>maybe float</code> を返します。行がないときの合計は SQL の <code>NULL</code> だからです。一方 <code>count</code> は常に <code>int</code> です。<code>agg</code> の後の <code>where</code> はグループ化後の行を絞り込むので、コンパイラは <code>HAVING</code> を出力します。</p>
    `,
    tryIt: `<code>user_id = group .user_id</code> を <code>user_id = .user_id</code> に変えてください。コンパイラはグループ化されていない列を拒否します。<code>group</code> を戻すと続行できます。`,
  },
  joins: {
    navTitle: "2 つのテーブルを結合",
    kicker: "レッスン 05 · 結合",
    title: "列がどちら側にあるか明示する",
    body: `
      <p>結合の条件では、<code>.&lt;x</code> が左側入力の列、<code>.&gt;x</code> が右側入力の列を表します。条件の中で裸の <code>.x</code> を書くと、推測ではなく親切なエラーになります。</p>
      <p>結合の後、列は再び普通の形に戻ります。両側に同じ名前がある場合、左側がその名前を保ち、右側には接頭辞が付きます。両方のテーブルに <code>id</code> があるので、<code>users</code> が左側のとき注文の id は <code>.right_id</code> です。</p>
    `,
    tryIt: `<code>&amp; where (.status == "paid")</code> を削除して実行してください。pending や refunded の注文も結合されます。元に戻すと paid の注文だけが見えます。`,
  },
  nulls: {
    navTitle: "null を扱う",
    kicker: "レッスン 06 · Null",
    title: "null は型の一部",
    body: `
      <p><code>leftJoin</code> の後、右側のすべての列は <code>maybe</code> になります。<code>maybe</code> の値は黙って数値に足せません。コンパイラは <code>NULL</code> の意味を明示するよう求めます。</p>
      <p>ここではまず右側を paid の注文に絞ります。<code>countOf .user_id</code> は実際の一致を数え、一致のないユーザーには <code>0</code> を返します。<code>coalesce 0.0</code> は空の合計をゼロにします。注文を 1 つも持たない Radia も登場します。</p>
    `,
    tryIt: `<code>revenue = coalesce 0.0 (sum .amount)</code> を <code>revenue = (sum .amount) + 1.0</code> に変えてください。コンパイラは数値を <code>maybe float</code> に足すことを拒否します。`,
  },
  windows: {
    navTitle: "ウィンドウで順位付け",
    kicker: "レッスン 07 · ウィンドウ",
    title: "行をまとめずに横断的に計算する",
    body: `
      <p>ウィンドウ関数は、各行ごとに関連する行の集合を読みます。<code>partition</code>、<code>order</code>、必要なら <code>frame</code> でウィンドウを記述し、<code>select</code> の中で普通の式として使います。</p>
      <p>SQL はウィンドウ関数を <code>WHERE</code> の後に評価するので、ウィンドウを絞り込みに直接書くことはできません。1 つのステージで <code>rn</code> を計算し、次のステージでその列を絞り込みます。コンパイラが順序を守らせます。</p>
    `,
    tryIt: `ウィンドウの <code>order</code> を <code>[desc .created_at, desc .id]</code> から <code>[asc .created_at, asc .id]</code> に変えてください。各ユーザーで最新の 2 件ではなく、最も古い 2 件が残るようになります。`,
  },
  report: {
    navTitle: "レポートを仕上げる",
    kicker: "レッスン 08 · 総仕上げ",
    title: "学んだすべてを 1 つのレポートに",
    body: `
      <p>定義は再利用できます。<code>paid</code> は一度だけ絞り込み、<code>summary</code> はそれをユーザーごとに集約します。その集計を <code>leftJoin</code> で <code>users</code> に結合すると、paid の注文がないユーザーも含め、すべてのユーザーがちょうど 1 行になります。</p>
      <p>次に <code>coalesce</code> が外部結合の null を取り除き、<code>rank</code> が売上順に顧客を並べます。<strong>実行</strong>を押して、選択中のページ内データベース（DuckDB または PGlite）でレポートを実行してください：10 人の顧客、1 つのリーダーボード。</p>
    `,
    tryIt: `<code>leftJoin</code> を <code>innerJoin</code> に変えてください。paid の注文がない顧客が消えます。戻すと再び 10 人全員が見えます。`,
  },
};
