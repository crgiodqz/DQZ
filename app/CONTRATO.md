# Contrato entre la interfaz y DQZ

La interfaz es HTML/CSS/JS plano en `app/ui/` (sin framework ni `node_modules`). Habla con Rust por:

```js
const { invoke } = window.__TAURI__.core;   // comandos: devuelven una Promise
const { listen } = window.__TAURI__.event;  // eventos: listen("nombre", e => e.payload)
```

Los argumentos van en un objeto con los nombres exactos de abajo: `invoke("analizar", { ruta })`.
`app/ui/index.html` + `prueba.js` es una página mínima que usa todo esto de punta a punta.

## Unidades y coordenadas
- Lo que escribe la usuaria (parámetros y configuración) va en **cm** (`_cm`), la geometría y los resultados en **mm** (`_mm`), los tiempos en **s**.
- **Página** (vista de revisión): mm, origen abajo a la izquierda, **y hacia arriba** (como el PDF). Para un canvas: `px = (x - vista.xmin)·k`, `py = (vista.ymax - y)·k`.
- **Pliego** (resultado): `x` de 0 a `ancho_mm` (a lo ancho del rollo), `y` de 0 a `largo_mm`, también hacia arriba. Cada pieza se dibuja aplicando su `matriz` `[a,b,c,d,e,f]` a su `contorno` de página: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`. Nunca intercambiar ejes al dibujar (sería un espejo).
- `Caja` = `{ xmin, ymin, xmax, ymax }`.

## Errores
Todo comando puede fallar con `{ codigo, mensaje, detalle }`: `mensaje` es para mostrarle a ella; `detalle` va detrás de "Ver detalle".

| codigo | mensaje (ejemplo) |
|---|---|
| `archivo_no_encontrado` | No encuentro ese archivo. ¿Lo moviste o le cambiaste el nombre? |
| `archivo` | No pude abrir ese archivo. |
| `no_es_pdf` | Ese archivo no es un PDF. Exportá las piezas desde Corel como PDF. |
| `pdf_ilegible` | No pude leer este PDF. Probá exportarlo de nuevo desde Corel. |
| `pdf_protegido` | Este PDF está protegido. Exportalo de nuevo desde Corel sin contraseña ni protección. |
| `sin_paginas` | El PDF está vacío: no tiene páginas. |
| `sin_piezas` | No encontré piezas en este PDF. ¿Lo exportaste con las piezas como curvas? |
| `sin_analisis` | Primero abrí un PDF. |
| `parametros` | Poné un ancho de rollo válido (en cm). / La separación tiene que estar entre 0 y 10 cm. / … |
| `nada_elegido` | No hay ninguna pieza tildada para acomodar. |
| `pieza_no_entra` | La pieza 56×80 no entra en 50 cm de ancho, ni girándola. |
| `acomodo` | No se pudo acomodar. |
| `sin_resultado` | Primero acomodá las piezas. |
| `ocupado` | Estoy terminando otra tarea. Esperá a que termine o cancelala. (`detalle`: `analizando`, `acomodando` o `exportando`) |
| `ya_existe` | Ya hay un archivo con ese nombre. ¿Lo reemplazo? (`detalle`: la ruta; si dice que sí, repetir con `sobrescribir: true`) |
| `destino_invalido` | No puedo guardar encima del PDF original. Elegí otro nombre. / Tiene que terminar en .pdf. |
| `carpeta` / `guardar` | No pude crear la carpeta de salida. / No pude guardar el PDF. ¿Hay lugar en el disco…? |
| `archivo_en_uso` | No pude guardar el PDF: puede que esté abierto en otro programa. Cerralo y probá de nuevo. |
| `exportar` | No se pudo armar el PDF de salida. |
| `configuracion` | No pude guardar la configuración. |
| `explorador` | No pude abrir el Explorador. |
| `arrastre` | No se pudo arrastrar el archivo. |
| `interno` | Algo salió mal adentro del programa. |

Solo una tarea pesada a la vez (analizar, acomodar/buscar más, exportar): otra devuelve `ocupado`.

## Comandos

### Abrir
- `ruta_inicial()` → `string | null`. PDF que llegó por la línea de comandos (acceso directo o "Abrir con"). Llamarlo una vez al cargar; después da `null`.
- `elegir_pdf()` → `string | null`. Diálogo "Abrir" de Windows (solo PDF). `null` = canceló.
- Arrastrar y soltar: escuchar el evento `archivo:soltado` (abajo) y llamar a `analizar`.
- `analizar({ ruta })` → `Resumen` (~1 s con el PDF real). Emite `analisis:etapa`. Reemplaza el PDF y borra el acomodo anterior.

`Resumen`:
```json
{
  "ruta": "C:\\...\\moldes.pdf", "archivo": "moldes.pdf",
  "pagina": Caja, "vista": Caja,
  "piezas": [{ "id": 0, "grupo": 3, "contorno": [[x, y], ...], "area_mm2": 4480.2, "caja": Caja, "marco": 0 | null }],
  "grupos": [{ "id": 3, "nombre": "56×80", "cantidad": 12, "etiqueta": "12 × 56×80", "piezas": [0, 4, ...] }],
  "marcos": [{ "id": 0, "caja": Caja, "ancho_mm": 1570, "alto_mm": 9320, "piezas": 32 }],
  "marco_principal": 0 | null,
  "ancho_sugerido_cm": 157.0 | null,
  "descartes": [{ "id": 0, "motivo": "marco", "texto": "Marco del pliego", "dudoso": false, "agrupable": false, "caja": Caja, "contorno": [[x, y], ...] }],
  "juntadas": [[2, 7], ...],
  "dudosos": 0, "area_total_mm2": 7629000.0,
  "avisos": ["Hay 2 contornos que no sé si son piezas (resaltados en la vista); no se acomodan salvo que los agrupes (Shift + clic y Agrupar)."],
  "detalle_tecnico": ["..."], "segundos": 0.72
}
```
- `contorno` ya viene simplificado para dibujar (0,3 mm). `grupo` es un índice de `grupos`. `marco` dice en qué marco del pliego está la pieza (para "solo lo del marco").
- `descartes` es lo que no es pieza, para pintarlo en gris. `motivo`: `marco`, `muy_grande`, `recorte_de_imagen`, `rebanadas`, `sombreado`, `contenido` (parte del diseño dentro de una pieza: conviene no dibujarlo). `dudoso: true` = resaltarlo. Los dudosos no se pueden tildar; se acomodan solo si se agrupan (un dudoso suelto puede ser un grupo propio). `id` es el índice en `descartes`. `agrupable: true` = descarte suelto (no es el marco ni está dentro de una pieza) que se puede meter en un grupo a mano; si no, no sale en el PDF.
- `juntadas` = grupos que se arman solos si `juntar_adentro` es `true`: una pieza con al menos la mitad de su área encima de otra más grande (un logo que asoma del borde). El marco del pliego no es pieza: nunca junta.
- Los grupos se nombran por tamaño ("56×80", cm de la caja); no se distingue "cuerpo" de "manga".
- Ancho por defecto: `ancho_sugerido_cm` o, si es `null`, `configuracion.ultimo_ancho_cm`.

### Acomodar
- `acomodar({ parametros })` → `Resultado` cuando termina el tiempo o se cancela. Mientras busca emite `acomodo:avance`.
```json
parametros = { "piezas": [0, 1, 5] | null, "ancho_cm": 157, "separacion_cm": 0.5, "giro_grados": 90,
               "tiempo_s": 60, "largo_max_cm": null, "semilla": 0,
               "grupos": [{ "piezas": [3, 4], "descartes": [1] }], "juntar_adentro": true }
```
  `piezas` = ids tildados (`null` = todas). Los demás campos son opcionales (por defecto: los de fábrica de la configuración); pasarlos siempre desde la configuración. Guarda `ancho_cm` como `ultimo_ancho_cm`.
  `grupos` (por defecto `[]`): cada grupo se acomoda como una sola pieza y sus miembros conservan las posiciones relativas del original. Solo cuentan las piezas tildadas; los descartes tienen que ser `agrupable`. Grupos que comparten algo se unen, y también con `juntadas` si `juntar_adentro` (por defecto `true`). Errores: `parametros` si un id no existe o no se puede agrupar; `pieza_no_entra` si el grupo entero no entra.
- `cancelar()` → nada. También corta un `analizar` en curso al terminar la etapa que está haciendo (falla con `cancelado`; la interfaz ya lo ignora). La búsqueda en curso termina en menos de 1 s (salvo en los primeros 1-2 s, mientras arma la primera solución) y `acomodar`/`buscar_mas` devuelven el mejor resultado hasta ahora con `cancelado: true`: es un resultado válido y exportable.
- `buscar_mas({ segundos })` → `Resultado`. Sigue desde el mejor resultado (nunca empeora). `segundos: null` usa `configuracion.buscar_mas_s`. Mismas piezas y parámetros que el último `acomodar`.

`Resultado`:
```json
{
  "ancho_mm": 1570, "largo_mm": 5856.4, "separacion_mm": 10, "giro_grados": 90,
  "aprovechamiento": 0.83, "area_piezas_mm2": 7629000, "piezas": 32,
  "segundos_busqueda": 80.2, "busquedas": 2, "cancelado": false,
  "largo_max_mm": 6000 | null, "supera_largo_max": false,
  "avisos": ["El pliego mide 612,3 cm de largo y supera el máximo de 600 cm."],
  "verificacion": { "ok": true, "superposiciones": 0, "separacion_minima_mm": 10.4, "dentro_del_ancho": true, "sin_espejos": true },
  "ubicaciones": [{ "pieza": 0, "grupo": 3, "giro": 90, "matriz": [a, b, c, d, e, f] }],
  "descartes": [{ "descarte": 1, "matriz": [a, b, c, d, e, f] }]
}
```
- `ubicaciones` trae una entrada por pieza (las de un grupo comparten la matriz) y `piezas` las cuenta todas. `descartes` son los descartes agrupados, con la matriz de su grupo.
- Si supera el largo máximo solo se avisa (`supera_largo_max` + aviso); no se corta ni se parte.
- `verificacion` se mide sobre los contornos reales. `ok: false` no debería pasar nunca: mostrar el aviso.

### Exportar
- `ruta_sugerida()` → `{ "ruta": "C:\\...\\moldes - acomodado.pdf", "existe": false }`. En `configuracion.carpeta_salida` o, si es `null`, junto al PDF original.
- `elegir_destino({ sugerida })` → `string | null`. Diálogo "Guardar como" (agrega `.pdf` si falta).
- `exportar({ ruta, sobrescribir })` → `Informe`. `ruta: null` = la sugerida. Si el archivo existe y `sobrescribir` no es `true`, falla con `ya_existe` (único caso que merece un modal). Emite `exportar:avance`. Usa `configuracion.userunit`. Escribe primero un temporal, así un error nunca deja un PDF a medias.
```json
Informe = { "ruta": "C:\\...\\moldes - acomodado.pdf", "bytes": 41700000, "segundos": 2.2,
            "ancho_mm": 1570, "largo_mm": 5856.4, "userunit": null,
            "verificacion_ok": true, "errores_verificacion": [], "avisos": [] }
```
  Si `verificacion_ok` es `false`, el PDF se guardó igual: mostrar `avisos[0]` bien visible.
- `mostrar_en_carpeta({ ruta })`: abre el Explorador con el archivo seleccionado. `abrir_carpeta({ ruta })`: abre la carpeta (o la del archivo).
- `arrastrar_archivo({ ruta })` → `"soltado" | "cancelado"`. Arrastra el PDF hacia otro programa. Llamarlo en el `mousedown` (botón izquierdo) del elemento del archivo, **sin** `draggable="true"` ni `preventDefault` del arrastre HTML: Windows toma el arrastre mientras el botón siga apretado.

### Configuración
- `leer_configuracion()` → `{ "configuracion": Configuracion, "ruta": "...\\configuracion.json", "aviso": string | null }` (`aviso` si el archivo estaba roto y se usaron los valores de fábrica).
- `guardar_configuracion({ configuracion })` → `Configuracion` tal como quedó guardada (los valores fuera de rango vuelven al de fábrica).
- `registrar_error({ entrada: { hacia, codigo, mensaje, detalle } })`: deja el error en `errores.jsonl` (carpeta de configuración, máx. 200 KB; también los panics de Rust). La carpeta del usuario se guarda como `%USERPROFILE%`.
- `armar_informe({ parametros })` → texto (versión, Windows, últimos 8 errores, parámetros). `guardar_informe({ texto })` → ruta del `.txt` o `null`. Nada se envía solo.
```json
Configuracion = { "separacion_cm": 0.5, "giro_grados": 0, "tiempo_s": 60, "buscar_mas_s": 120,
                  "largo_max_cm": null, "userunit": null, "tema": "claro" | "oscuro", "version_config": 1,
                  "ultimo_ancho_cm": null, "carpeta_salida": null }
```
  `giro_grados`: 0 (sin girar) por defecto; 90, o "giro fino" = 45 o 15. `version_config`: las configuraciones de la 0.1.0 (sin este campo) se migran una vez a giro 0 y tema claro. `userunit`: `null` (por defecto, tamaño real) o por ejemplo 10. Rangos: separación 0-10 cm, tiempos 5-3600 s.
- `elegir_carpeta()` → `string | null` (para `carpeta_salida`).

### Estado
- `estado()` → `{ "version": "0.1.0", "motor": "sparrow 0.3.0 …", "tarea": "acomodando" | null, "analisis": Resumen | null, "resultado": Resultado | null }`. Para reconstruir la pantalla si se recarga la página (F5) sin perder el trabajo.

### Programa
- `buscar_actualizacion()` → `{ "version": "0.2.0" } | null` (`null` = ya está la última). Sin internet falla con codigo `actualizar`; la búsqueda del arranque lo ignora.
- `instalar_actualizacion()`: descarga (emite `actualizacion:avance` `{ "fraccion": 0.4 | null }`), verifica la firma, instala y reinicia. Falla con `ocupado` si hay otra tarea.
- `abrir_descargas()`: abre la página de la última release.
- `revisar_instalacion()` → `[{ "nombre", "ok", "texto", "detalle": string | null, "arreglar": { "accion", "texto" } | null }]` (~1 s). `accion`: `carpeta_por_defecto`, `restablecer_configuracion` o `descargar` (esta llama a `abrir_descargas`).
- `arreglar_instalacion({ accion })` → `Configuracion`.

## Eventos
| evento | payload |
|---|---|
| `archivo:soltado` | `{ "ruta": "C:\\...\\x.pdf" \| null, "rutas": [...] }` — `ruta` es el primer PDF soltado; `null` si no había ninguno. |
| `analisis:etapa` | `{ "etapa": "leyendo" \| "interpretando" \| "detectando" }` |
| `acomodo:avance` | `{ "fase": "construyendo" \| "explorando" \| "comprimiendo", "segundos": 12.3, "segundos_total": 60, "largo_mm": 6012.5 \| null, "aprovechamiento": 0.81 \| null, "ubicaciones": [...] \| null, "descartes": [...] \| null }` |
| `exportar:avance` | `{ "etapa": "preparando" \| "armando" \| "guardando" \| "verificando" \| "listo", "fraccion": 0.4 }` |

- `acomodo:avance` llega al cambiar de fase (sin `largo_mm` ni `ubicaciones`) y en **cada mejora** (con el largo nuevo y las posiciones de todas las piezas): con eso se dibuja el pliego que se va acortando. Las mejoras llegan seguidas al principio (con el PDF real, ~120 en 60 s): dibujar en `requestAnimationFrame` con la última recibida. El tiempo transcurrido entre avisos lo lleva la interfaz con su propio reloj.

## Cómo probar
```powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\DQZ-target"
cargo run -p dqz-app --release                 # abre la ventana (DQZ.exe)
cargo run -p dqz-app --release -- "C:\ruta\moldes.pdf"   # abre ya con un PDF
cargo test --release                            # motor, incluida la API (motor/tests/sesion.rs)
```
Con `$env:DQZ_PDF_REAL` apuntando a un PDF real, `cargo test --release -p dqz_motor --test sesion` lo prueba de punta a punta (análisis, cancelación, 60 s + buscar más, exportar). En la ventana, F12 abre las herramientas de desarrollo solo en compilación de depuración (`cargo run -p dqz-app`).
