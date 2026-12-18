import type { MessageKey } from "./en";

// 日本語の UI 文言。HTML を含む値はこの静的カタログ由来で、動的引数は呼び出し側でエスケープします。

export const ja: Record<MessageKey, string> = {
  "meta.title": "Cagara Playground — 型で確かめられる SQL",
  "meta.description":
    "Cagara Playground：SQL にコンパイルされる型付きクエリ言語を、インタラクティブなチュートリアルで学習。コンパイラ、DuckDB、PGlite はすべてブラウザ内で動作します。",

  "nav.guide": "言語ガイド",
  "nav.github": "GitHub",
  "nav.languageAria": "言語",
  "nav.projectLinks": "プロジェクトリンク",

  "hero.badge": "すべてブラウザ内で動作",
  "hero.titleHtml": "<span>型で確かめる</span> <em>SQL。</em>",
  "hero.lede":
    "Cagara は SQL にコンパイルされる小さな型付きクエリ言語です。パイプラインを書き、データベースより先にコンパイラに間違いを見つけてもらい、DuckDB や PGlite で実行できます——すべてこのページの中で。",
  "hero.metaLessons": "8 レッスン",
  "hero.metaTime": "約 10 分",
  "hero.metaInstall": "インストール不要",
  "hero.jump": "プレイグラウンドを開く",

  "rail.lessons": "レッスン",
  "rail.progress": "完了 {done} / {total}",
  "rail.allComplete": "すべてのレッスンが完了しました",
  "rail.completedSuffix": "、完了",
  "rail.lessonAria": "レッスン {number}：{title}{completed}",
  "try.label": "試してみる",
  "lesson.previous": "← 前へ",
  "lesson.next": "次のレッスン",
  "lesson.last": "最後のレッスン",
  "lesson.footPrompt": "言語全体を一か所で学びたいですか？",
  "lesson.footLink": "ガイドを読む",

  "workbench.saved": "ローカルに保存済み",
  "workbench.statusAria": "実行環境の状態",
  "workbench.saving": "保存中…",
  "workbench.notSaved": "未保存",
  "workbench.engine": "エンジン",
  "workbench.engineGroupAria": "ページ内データベースエンジン",
  "workbench.engineDuckdbTitle": "ページ内 DuckDB",
  "workbench.enginePgliteTitle": "ページ内 PGlite（PostgreSQL）",
  "workbench.target": "ターゲット",
  "workbench.targetAria": "SQL 方言のターゲット",
  "workbench.targetTitle":
    "コンパイル先の SQL 方言。ターゲットが選択中のエンジンと一致すると、そのまま実行して結果を表示します。",
  "workbench.run": "実行",
  "workbench.runTitle": "コンパイルして実行（エディタで Ctrl または ⌘ + Enter）",
  "workbench.editorTitle": "エディタ",
  "workbench.editorHint": "ライブ LSP · 入力と同時にエラー · ページ内で結果表示",
  "workbench.resetLesson": "このレッスンをリセット",
  "workbench.tabSql": "SQL",
  "workbench.tabSqlErrorAria": "SQL、コンパイルエラーあり",
  "workbench.tabResults": "結果",
  "workbench.tabData": "データ",
  "workbench.tabsAria": "出力ビュー",
  "workbench.outputAria": "コンパイラの出力",
  "workbench.editorAria": "Cagara ソースエディタ",
  "workbench.guideAria": "インタラクティブなチュートリアル",
  "workbench.workbenchAria": "プレイグラウンド",
  "workbench.publicSchema": "public スキーマ",
  "workbench.copySql": "SQL をコピー",
  "workbench.copied": "コピーしました",
  "workbench.copyFailed": "コピー失敗",
  "workbench.engineInPage": "{engine} · ページ内",
  "workbench.footnote":
    "このページのすべて——Cagara コンパイラ、DuckDB、PGlite——は WebAssembly としてブラウザ内で動作します。コンパイラは Cagara VS Code 拡張と同じモジュールです。サーバーもアカウントも不要で、クエリがこのタブから出ることはありません。",

  "loadingProgressAria": "ダウンロード進捗",

  "status.compilerBooting": "コンパイラ起動中",
  "status.compilerReady": "コンパイラ {version}",
  "status.compilerOffline": "コンパイラ利用不可",
  "status.compilerBootingTitle": "cagara.wasm をダウンロードしてコンパイル中",
  "status.compilerReadyTitle": "Cagara {version} がこのページで WebAssembly として動作中",
  "status.engineLoading": "{engine} を読み込み中",
  "status.engineLoadingPct": "{engine} {pct}%",
  "status.engineLoadingTitle": "{engine} を読み込み中",
  "status.engineLoadingPctTitle": "{engine} を読み込み中（{pct}%）",
  "status.engineReady": "{engine} {version}",
  "status.engineReadyTitle": "{name} がこのページの Web Worker で動作中",
  "status.engineOffline": "{engine} 利用不可",

  "compile.booting": "コンパイラ起動中…",
  "compile.compiling": "コンパイル中…",
  "compile.compiledIn": "コンパイル時間 {time}",
  "compile.noMain": "main 定義がありません",
  "compile.failed": "コンパイル失敗",
  "compile.unavailable": "コンパイラ利用不可",

  "count.rows.one": "{count} 行",
  "count.rows.other": "{count} 行",
  "count.columns.one": "{count} 列",
  "count.columns.other": "{count} 列",
  "count.errors.one": "{count} 件のエラー",
  "count.errors.other": "{count} 件のエラー",
  "count.warnings.one": "{count} 件の警告",
  "count.warnings.other": "{count} 件の警告",

  "sql.bootingTitle": "Cagara コンパイラを起動中",
  "sql.bootingBody":
    "8 MB の WebAssembly モジュールを一度だけダウンロードしてコンパイルします。このタブでの編集はずっとこれを使い、初回アクセス後はキャッシュされます。",
  "sql.compilingTitle": "クエリをコンパイル中",
  "sql.compilingBody": "コンパイラが解析し、型検査を行い、パイプラインを SQL に変換しています。",
  "sql.emptyTitle": "main 定義がありません",
  "sql.emptyBody":
    "Cagara ファイルは <code>main</code> 定義をコンパイルします。末尾に追加すると——たとえば <code>main = people</code>——ここに SQL が表示されます。",
  "sql.errorBadge": "コンパイルエラー",
  "sql.errorSub": "コンパイラは SQL 生成の前で止まりました。修正すると、SQL と結果が更新されます。",
  "sql.fatalTitle": "コンパイラを起動できませんでした",
  "sql.fatalReload": "ページを再読み込みして再試行してください。",
  "sql.chipCompiling": "コンパイル中…",
  "sql.chipCompiled": "コンパイル済み",
  "sql.target": "ターゲット",

  "diag.error": "エラー",
  "diag.warning": "警告",
  "diag.info": "情報",
  "diag.location": "行 {line}、列 {column}",
  "diag.line": "行 {line}",

  "results.fatalTitle": "結果を表示できません",
  "results.fatalBody":
    "コンパイラを起動できなかったため、実行する SQL がまだありません。ページを再読み込みして再試行してください。",
  "results.waitingTitle": "有効なクエリを待っています",
  "results.waitingBody":
    "コンパイラは現在 SQL を生成していません。エラーを修正するか、SQL タブを開いて診断を確認してください。",
  "results.viewError": "コンパイルエラーを表示",
  "results.emptyTitle": "まだ実行するものがありません",
  "results.emptyBody":
    "ファイルに <code>main = …</code> 定義を追加すると、ここに結果が表示されます。",
  "results.previewTitle": "{target} をプレビュー中",
  "results.previewNoEngineBody":
    "SQL タブのクエリは <strong>{target}</strong> 向けにコンパイルされています。ページ内の結果は <strong>{engine}</strong> で実行できるので、このクエリを実行するにはターゲットを {engine} に切り替えてください。",
  "results.previewOtherEngineBody":
    "この SQL は <strong>{target}</strong> 向けにコンパイルされていますが、選択中のエンジンは <strong>{engine}</strong> です。実行するには <strong>{other}</strong> に切り替えてください。",
  "results.switchTarget": "ターゲットを {engine} に切り替え",
  "results.runWith": "{other} で実行",
  "results.startEngineTitle": "{engine} をブラウザで起動中",
  "results.startEngineLead": "SQL の準備ができました。",
  "results.engineCouldNotStartTitle": "{engine} を起動できませんでした",
  "results.engineCouldNotStartBody":
    "SQL はコンパイルされましたが、ページ内の {engine} データベースを利用できません。",
  "results.runningTitle": "{engine} で実行中",
  "results.runningBody": "ページ内データベースの Worker で生成された SQL を実行しています。",
  "results.errorTitle": "{engine} はこの SQL を実行できませんでした",
  "results.engineFailedNoMessage": "{engine} はエラーメッセージなしで失敗しました",
  "results.viewSql": "SQL を表示",
  "results.updating": "更新中…",
  "results.running": "実行中…",
  "results.noRows": "クエリは行を返しませんでした。",
  "results.bootCompilerTitle": "コンパイラを起動中",
  "results.bootCompilerBody":
    "Cagara を読み込んでいます。コンパイルが終わり次第、{engine} がクエリを実行します。",
  "results.bootBothTitle": "コンパイラと {engine} を起動中",
  "results.bootBothBody":
    "2 つの WebAssembly モジュールを並行して読み込んでいます：Cagara がクエリをコンパイルし、{engine} が実行します。データがブラウザの外に出ることはありません。",
  "results.bootBothTableBody":
    "2 つの WebAssembly モジュールを並行して読み込んでいます。両方の準備ができ次第、結果テーブルが表示されます。",
  "results.compilingBody":
    "コンパイラが終わり次第、{engine} が生成された SQL を実行します。",

  "engine.load.duckdbHtml":
    "ページ内 DuckDB データベースを読み込み、<code>public.users</code> と <code>public.orders</code> にサンプルデータを投入しています。",
  "engine.load.pgliteHtml":
    "WebAssembly で PostgreSQL（PGlite）を起動し、<code>public.users</code> と <code>public.orders</code> にサンプルデータを投入しています。初回読み込みでは約 15 MB の Postgres wasm とデータを取得します。",

  "data.engineErrorBody": "ページ内データベースを利用できないため、サンプルテーブルを表示できません。",
  "data.loadingTitle": "サンプルテーブルを読み込み中",
  "data.loadingBody":
    "ブラウザ内で {engine} から <code>public.users</code> と <code>public.orders</code> をクエリしています。",
  "data.errorTitle": "サンプルデータを読み込めませんでした",
  "data.errorFallback": "ページ内データベースからエラーメッセージは返されませんでした",
  "data.retry": "再試行",
  "data.chip": "ページ内 {engine}",
  "data.seeded": "· このタブで初期化済み",
  "data.intro":
    "Cagara の宣言がテーブルを表し、ページ内データベースが行を保持します。ここにあるのはレッスンでクエリする 2 つのテーブルで、ページ読み込み時にブラウザ内で作成されます。エディタで宣言を編集するとコンパイラがそれに照らして検査します——データ自体はここにあります。ツールバーでエンジンを切り替えると、同じクエリを DuckDB や PGlite で実行できます。",
  "data.usersDescription": "10 人のユーザー。Radia には注文がないので、外部結合の練習にちょうどよいです。",
  "data.queryFailed": "{table} のクエリに失敗しました",
  "data.ordersDescription":
    "9 人のユーザーによる 24 件の注文。ステータスは paid、pending、refunded、cancelled です。",
};
