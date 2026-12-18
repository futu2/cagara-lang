import type { MessageKey } from "./en";

// Mensajes de la interfaz en español. Los valores con HTML proceden de este
// catálogo estático; los argumentos dinámicos los escapa quien llama.

export const es: Record<MessageKey, string> = {
  "meta.title": "Cagara Playground — SQL que puedes comprobar con tipos",
  "meta.description":
    "Cagara Playground: un lenguaje de consulta tipado que compila a SQL. Aprende con un tutorial interactivo mientras el compilador, DuckDB y PGlite se ejecutan por completo en tu navegador.",

  "nav.guide": "Guía del lenguaje",
  "nav.github": "GitHub",
  "nav.languageAria": "Idioma",
  "nav.projectLinks": "Enlaces del proyecto",

  "hero.badge": "Se ejecuta por completo en tu navegador",
  "hero.titleHtml": "<span>SQL que puedes</span> <em>comprobar.</em>",
  "hero.lede":
    "Cagara es un pequeño lenguaje de consulta tipado que compila a SQL. Escribe un pipeline, deja que el compilador detecte los errores antes que la base de datos y ejecútalo con DuckDB o PGlite: todo dentro de esta página.",
  "hero.metaLessons": "8 lecciones",
  "hero.metaTime": "~10 minutos",
  "hero.metaInstall": "nada que instalar",
  "hero.jump": "Abrir el playground",

  "rail.lessons": "Lecciones",
  "rail.progress": "{done} de {total} completadas",
  "rail.allComplete": "Todas las lecciones completadas",
  "rail.completedSuffix": ", completada",
  "rail.lessonAria": "Lección {number}: {title}{completed}",
  "try.label": "Pruébalo",
  "lesson.previous": "← Anterior",
  "lesson.next": "Siguiente lección",
  "lesson.last": "Última lección",
  "lesson.footPrompt": "¿Quieres aprender todo el lenguaje en un solo sitio?",
  "lesson.footLink": "Leer la guía",

  "workbench.saved": "guardado localmente",
  "workbench.statusAria": "Estado de ejecución",
  "workbench.saving": "guardando…",
  "workbench.notSaved": "sin guardar",
  "workbench.engine": "Motor",
  "workbench.engineGroupAria": "Motor de base de datos en la página",
  "workbench.engineDuckdbTitle": "DuckDB en la página",
  "workbench.enginePgliteTitle": "PGlite en la página (PostgreSQL)",
  "workbench.target": "Destino",
  "workbench.targetAria": "Dialecto SQL de destino",
  "workbench.targetTitle":
    "Dialecto SQL al que compilar. Los resultados en vivo se ejecutan cuando el destino coincide con el motor seleccionado.",
  "workbench.run": "Ejecutar",
  "workbench.runTitle": "Compilar y ejecutar (Ctrl o ⌘ + Enter en el editor)",
  "workbench.editorTitle": "Editor",
  "workbench.editorHint": "LSP en vivo · errores mientras escribes · resultados en la página",
  "workbench.resetLesson": "Restablecer lección",
  "workbench.tabSql": "SQL",
  "workbench.tabSqlErrorAria": "SQL, error de compilación",
  "workbench.tabResults": "Resultados",
  "workbench.tabData": "Datos",
  "workbench.tabsAria": "Vistas de salida",
  "workbench.outputAria": "Salida del compilador",
  "workbench.editorAria": "Editor de código de Cagara",
  "workbench.guideAria": "Tutorial interactivo",
  "workbench.workbenchAria": "Playground",
  "workbench.publicSchema": "esquema public",
  "workbench.copySql": "Copiar SQL",
  "workbench.copied": "Copiado",
  "workbench.copyFailed": "Error al copiar",
  "workbench.engineInPage": "{engine} · en la página",
  "workbench.footnote":
    "Todo en esta página —el compilador de Cagara, DuckDB y PGlite— se ejecuta como WebAssembly en tu navegador. El compilador es el mismo módulo que distribuye la extensión de VS Code de Cagara. Sin servidor, sin cuenta y sin consultas que salgan de esta pestaña.",

  "loadingProgressAria": "Progreso de descarga",

  "status.compilerBooting": "Compilador iniciando",
  "status.compilerReady": "Compilador {version}",
  "status.compilerOffline": "Compilador no disponible",
  "status.compilerBootingTitle": "Descargando y compilando cagara.wasm",
  "status.compilerReadyTitle": "Cagara {version} ejecutándose como WebAssembly en esta página",
  "status.engineLoading": "{engine} cargando",
  "status.engineLoadingPct": "{engine} {pct}%",
  "status.engineLoadingTitle": "Cargando {engine}",
  "status.engineLoadingPctTitle": "Cargando {engine} ({pct}%)",
  "status.engineReady": "{engine} {version}",
  "status.engineReadyTitle": "{name} ejecutándose en un Web Worker en esta página",
  "status.engineOffline": "{engine} no disponible",

  "compile.booting": "Iniciando compilador…",
  "compile.compiling": "Compilando…",
  "compile.compiledIn": "Compilado en {time}",
  "compile.noMain": "Sin definición main",
  "compile.failed": "Error de compilación",
  "compile.unavailable": "Compilador no disponible",

  "count.rows.one": "{count} fila",
  "count.rows.other": "{count} filas",
  "count.columns.one": "{count} columna",
  "count.columns.other": "{count} columnas",
  "count.errors.one": "{count} error",
  "count.errors.other": "{count} errores",
  "count.warnings.one": "{count} aviso",
  "count.warnings.other": "{count} avisos",

  "sql.bootingTitle": "Iniciando el compilador de Cagara",
  "sql.bootingBody":
    "Se descarga y compila una sola vez el módulo WebAssembly de 8 MB. Permanece en esta pestaña para cada edición y se guarda en caché tras la primera visita.",
  "sql.compilingTitle": "Compilando tu consulta",
  "sql.compilingBody": "El compilador está analizando, comprobando tipos y traduciendo el pipeline a SQL.",
  "sql.emptyTitle": "Sin definición main",
  "sql.emptyBody":
    "Un archivo de Cagara compila su definición <code>main</code>. Añade una al final —por ejemplo <code>main = people</code>— y el SQL aparecerá aquí.",
  "sql.errorBadge": "Error de compilación",
  "sql.errorSub":
    "El compilador se detuvo antes de generar SQL. Corrígelo y el SQL y los resultados se actualizarán.",
  "sql.fatalTitle": "El compilador no pudo iniciarse",
  "sql.fatalReload": "Recarga la página para intentarlo de nuevo.",
  "sql.chipCompiling": "Compilando…",
  "sql.chipCompiled": "Compilado",
  "sql.target": "destino",

  "diag.error": "error",
  "diag.warning": "aviso",
  "diag.info": "info",
  "diag.location": "línea {line}, columna {column}",
  "diag.line": "línea {line}",

  "results.fatalTitle": "Los resultados no están disponibles",
  "results.fatalBody":
    "El compilador no pudo iniciarse, así que aún no hay SQL que ejecutar. Recarga la página para intentarlo de nuevo.",
  "results.waitingTitle": "Esperando una consulta válida",
  "results.waitingBody":
    "El compilador no está generando SQL ahora mismo. Corrige el error o abre la pestaña SQL para leer el diagnóstico.",
  "results.viewError": "Ver error de compilación",
  "results.emptyTitle": "Aún no hay nada que ejecutar",
  "results.emptyBody":
    "Añade una definición <code>main = …</code> al archivo y su resultado aparecerá aquí.",
  "results.previewTitle": "Vista previa de {target}",
  "results.previewNoEngineBody":
    "El SQL de la pestaña SQL está compilado para <strong>{target}</strong>. Los resultados en la página se ejecutan con <strong>{engine}</strong>, así que cambia el destino a {engine} para ejecutar esta consulta.",
  "results.previewOtherEngineBody":
    "El SQL está compilado para <strong>{target}</strong>, pero el motor seleccionado es <strong>{engine}</strong>. Cambia a <strong>{other}</strong> para ejecutarlo.",
  "results.switchTarget": "Cambiar destino a {engine}",
  "results.runWith": "Ejecutar con {other}",
  "results.startEngineTitle": "Iniciando {engine} en tu navegador",
  "results.startEngineLead": "El SQL está listo.",
  "results.engineCouldNotStartTitle": "{engine} no pudo iniciarse",
  "results.engineCouldNotStartBody":
    "El SQL se compiló, pero la base de datos {engine} en la página no está disponible.",
  "results.runningTitle": "Ejecutando en {engine}",
  "results.runningBody": "Ejecutando el SQL generado en el worker de base de datos de la página.",
  "results.errorTitle": "{engine} no pudo ejecutar este SQL",
  "results.engineFailedNoMessage": "{engine} falló sin un mensaje de error",
  "results.viewSql": "Ver SQL",
  "results.updating": "Actualizando…",
  "results.running": "Ejecutando…",
  "results.noRows": "La consulta no devolvió filas.",
  "results.bootCompilerTitle": "Iniciando el compilador",
  "results.bootCompilerBody":
    "Cagara está cargando. {engine} ejecutará la consulta en cuanto termine la compilación.",
  "results.bootBothTitle": "Iniciando el compilador y {engine}",
  "results.bootBothBody":
    "Dos módulos WebAssembly se cargan en paralelo: Cagara compila la consulta y {engine} la ejecuta. Nada sale de tu navegador.",
  "results.bootBothTableBody":
    "Dos módulos WebAssembly se cargan en paralelo. La tabla de resultados aparecerá en cuanto ambos estén listos.",
  "results.compilingBody":
    "{engine} ejecutará el SQL generado en cuanto termine el compilador.",

  "engine.load.duckdbHtml":
    "Cargando la base de datos DuckDB de la página e insertando datos en <code>public.users</code> y <code>public.orders</code>.",
  "engine.load.pgliteHtml":
    "Iniciando PostgreSQL en WebAssembly (PGlite) e insertando datos en <code>public.users</code> y <code>public.orders</code>. La primera carga descarga unos 15 MB de wasm y datos de Postgres.",

  "data.engineErrorBody":
    "La base de datos de la página no está disponible, así que no se pueden mostrar las tablas de ejemplo.",
  "data.loadingTitle": "Cargando las tablas de ejemplo",
  "data.loadingBody":
    "Consultando <code>public.users</code> y <code>public.orders</code> desde {engine} en tu navegador.",
  "data.errorTitle": "No se pudieron cargar los datos de ejemplo",
  "data.errorFallback": "la base de datos de la página no devolvió ningún mensaje de error",
  "data.retry": "Reintentar",
  "data.chip": "{engine} en la página",
  "data.seeded": "· inicializadas en esta pestaña",
  "data.intro":
    "Las declaraciones de Cagara describen tablas; la base de datos de la página guarda las filas. Estas son las dos tablas que consultan las lecciones, creadas en tu navegador al cargar la página. Edita una declaración en el editor y el compilador la comprobará: los datos viven aquí. Cambia el motor en la barra de herramientas para ejecutar las mismas consultas en DuckDB o PGlite.",
  "data.usersDescription":
    "Diez personas. Radia no tiene pedidos, algo útil para practicar joins externos.",
  "data.queryFailed": "error al consultar {table}",
  "data.ordersDescription":
    "Veinticuatro pedidos de nueve usuarios, con estados pagado, pendiente, reembolsado y cancelado.",
};
