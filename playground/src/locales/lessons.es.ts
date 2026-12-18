import type { LessonId, LessonText } from "../lessons";

// Textos de las lecciones en español. Los programas iniciales siguen en src/lessons.ts.

export const esLessons: Record<LessonId, LessonText> = {
  values: {
    navTitle: "Las consultas son valores",
    kicker: "Lección 01 · Fundamentos",
    title: "Una consulta es solo un valor",
    body: `
      <p>Cagara es un pequeño <strong>lenguaje de consulta tipado</strong> que compila a SQL. Un archivo es una lista de definiciones; cada definición construye un valor, y <code>main</code> es el valor que el compilador convierte en una sentencia.</p>
      <p>Empieza con <code>values</code>, una tabla escrita fila a fila. El operador <code>&amp;</code> hace pasar esa tabla por una etapa: <code>where</code> conserva las filas que coinciden y <code>select</code> elige columnas. No hay que montar un <code>SELECT … FROM</code>: el pipeline <em>es</em> la consulta.</p>
    `,
    tryIt: `Cambia <code>8.5</code> por <code>9.2</code> y verás que los resultados se reducen a Ada. Después añade <code>{ id = 4, name = "Edsger", score = 8.7 }</code> a <code>people</code>; baja el umbral para que vuelva a aparecer.`,
  },
  columns: {
    navTitle: "Las columnas se comprueban",
    kicker: "Lección 02 · Tipos",
    title: "El compilador conoce tus columnas",
    body: `
      <p>Una tabla real se declara con su tipo de fila. Esa anotación es la fuente de verdad del compilador: sin conexión ni inspección en vivo del esquema. Y como cada etapa arrastra su tipo de fila, <code>.age</code> se comprueba contra la declaración antes de que llegue ningún SQL a la base de datos.</p>
      <p>Si escribes mal una columna, Cagara la señala y enumera las que sí existen. Los paneles de SQL y resultados se actualizan mientras escribes.</p>
    `,
    tryIt: `En el registro de <code>select</code>, cambia <code>age = .age</code> por <code>age = .years</code>. Lee el error del compilador y luego deshazlo para volver a ejecutar la consulta.`,
  },
  pipeline: {
    navTitle: "Construye un pipeline",
    kicker: "Lección 03 · Pipelines",
    title: "Una consulta, una pila de etapas",
    body: `
      <p><code>&amp;</code> aplica la etapa de la derecha a la consulta de la izquierda. Cada etapa es una función normal —<code>where</code> filtra, <code>select</code> proyecta, <code>order</code> ordena, <code>limit</code> pagina— así que las etapas se componen en orden de lectura y una consulta se puede dividir en cualquier punto.</p>
      <p>El compilador se encarga de la forma del SQL: un filtro después de una agregación se convierte en <code>HAVING</code>, un filtro después de un límite se convierte en una subconsulta, etc. Tú sigues pensando en pipelines.</p>
    `,
    tryIt: `Intercambia las dos últimas etapas para que <code>&amp; limit 5</code> vaya antes de <code>&amp; order [desc .amount, asc .order_id]</code>. Primero se eligen cinco filas y luego se ordenan: otra respuesta.`,
  },
  aggregate: {
    navTitle: "Agrupa y agrega",
    kicker: "Lección 04 · Agregación",
    title: "Agrupar es explícito",
    body: `
      <p><code>agg</code> reduce las filas a grupos. Marca cada clave de agrupación con <code>group</code>; cualquier otro campo debe ser una agregación. Nada de adivinar ni de columnas sin agrupar por accidente.</p>
      <p><code>sum</code> devuelve <code>maybe float</code> porque la suma de cero filas es <code>NULL</code> en SQL, mientras que <code>count</code> siempre es <code>int</code>. Un <code>where</code> después de <code>agg</code> filtra las filas agrupadas, así que el compilador emite <code>HAVING</code>.</p>
    `,
    tryIt: `Cambia <code>user_id = group .user_id</code> por <code>user_id = .user_id</code>. El compilador rechaza la columna sin agrupar. Vuelve a poner <code>group</code> para continuar.`,
  },
  joins: {
    navTitle: "Une dos tablas",
    kicker: "Lección 05 · Joins",
    title: "Di de qué lado está cada columna",
    body: `
      <p>En el predicado de un join, <code>.&lt;x</code> nombra una columna de la entrada izquierda y <code>.&gt;x</code> una de la derecha. Un <code>.x</code> suelto dentro del predicado es un error útil, no una conjetura.</p>
      <p>Después del join, las columnas vuelven a ser normales. Donde ambos lados comparten nombre, la izquierda lo conserva y la derecha recibe un prefijo: ambas tablas tienen <code>id</code>, así que el id del pedido es <code>.right_id</code> cuando <code>users</code> está a la izquierda.</p>
    `,
    tryIt: `Quita <code>&amp; where (.status == "paid")</code> y ejecútalo. Los pedidos pendientes y reembolsados también se unen. Vuelve a ponerlo para ver solo los pagados.`,
  },
  nulls: {
    navTitle: "Maneja los null",
    kicker: "Lección 06 · Nulls",
    title: "El null forma parte del tipo",
    body: `
      <p>Después de un <code>leftJoin</code>, todas las columnas del lado derecho pasan a ser <code>maybe</code>. Un valor <code>maybe</code> no se puede sumar a un número sin más: el compilador te obliga a decir qué significa <code>NULL</code>.</p>
      <p>Aquí el lado derecho se reduce primero a pedidos pagados. <code>countOf .user_id</code> cuenta coincidencias reales y devuelve <code>0</code> para usuarios sin ninguna; <code>coalesce 0.0</code> convierte una suma vacía en cero. Radia, que no tiene ningún pedido, sigue apareciendo.</p>
    `,
    tryIt: `Sustituye <code>revenue = coalesce 0.0 (sum .amount)</code> por <code>revenue = (sum .amount) + 1.0</code>. El compilador se niega a sumar un número a un <code>maybe float</code>.`,
  },
  windows: {
    navTitle: "Ordena con ventanas",
    kicker: "Lección 07 · Ventanas",
    title: "Calcula entre filas sin colapsarlas",
    body: `
      <p>Una función de ventana lee un conjunto de filas relacionadas para cada fila. Describe la ventana con un spec —<code>partition</code>, <code>order</code> y, opcionalmente, <code>frame</code>— y úsala como una expresión normal dentro de <code>select</code>.</p>
      <p>SQL evalúa las funciones de ventana después de <code>WHERE</code>, así que una ventana no puede aparecer directamente en un filtro. Calcula <code>rn</code> en una etapa y filtra esa columna en la siguiente. El compilador impone el orden por ti.</p>
    `,
    tryIt: `Cambia el <code>order</code> de la ventana de <code>[desc .created_at, desc .id]</code> a <code>[asc .created_at, asc .id]</code>. Ahora se conservan los dos pedidos más antiguos de cada usuario en vez de los dos más recientes.`,
  },
  report: {
    navTitle: "Entrega un informe",
    kicker: "Lección 08 · Todo junto",
    title: "Un informe con todo lo aprendido",
    body: `
      <p>Las definiciones se reutilizan: <code>paid</code> filtra una vez y <code>summary</code> lo agrupa por usuario. Si unes ese resumen a <code>users</code> con un <code>leftJoin</code>, cada usuario tiene exactamente una fila, incluso los que no tienen pedidos pagados.</p>
      <p>Después, <code>coalesce</code> elimina los null del join externo y <code>rank</code> ordena a los clientes por ingresos. Pulsa <strong>Ejecutar</strong> para ejecutar el informe en la base de datos en la página seleccionada (DuckDB o PGlite): diez clientes, una clasificación.</p>
    `,
    tryIt: `Cambia <code>leftJoin</code> por <code>innerJoin</code>. Desaparecen los clientes sin pedidos pagados. Vuelve a cambiarlo para ver otra vez a los diez.`,
  },
};
