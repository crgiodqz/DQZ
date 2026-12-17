// Interfaz de DQZ. Todo lo que habla con Rust pasa por api.js (ver app/CONTRATO.md).
(() => {
  "use strict";
  const api = window.DQZApi;
  const $ = (id) => document.getElementById(id);
  const ic = (n, cls = "") => `<svg class="i ${cls}" aria-hidden="true"><use href="#i-${n}"/></svg>`;
  const fmt = (n, d = 1) => Number(n).toLocaleString("es-AR", { minimumFractionDigits: d, maximumFractionDigits: d });
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  function parseNum(s) {
    const t = String(s).trim().replace(/\s/g, "").replace(",", ".");
    return /^\d+(\.\d+)?$/.test(t) ? parseFloat(t) : NaN;
  }

  // ------------------------------------------------------------------ estado
  const CONFIG_BASE = { separacion_cm: 0.5, giro_grados: 0, tiempo_s: 60, buscar_mas_s: 120, largo_max_cm: null,
    userunit: null, tema: "claro", ultimo_ancho_cm: null, carpeta_salida: null };
  const S = {
    fase: "vacio",            // vacio | cargando | revisar | acomodando | resultado
    config: { ...CONFIG_BASE },
    resumen: null, tildadas: new Set(), paths: new Map(), descartes: [],
    resultado: null, ubic: null, largoVivo: null, aprovVivo: null, lref: 0,
    avance: null, ultAv: null, totalS: 60, exportado: null, exportando: null,
    tokenAnalisis: 0, cargaInicio: 0, hover: null, version: "",
    configAbierta: false, vacioPaso: null,
    sel: new Set(), gruposManual: [], caja: null, ubicDesc: null, descPath: new Map(),
  };
  let ui = { lateral: true, relPagina: 1, relPliego: 1, sonido: true, volumen: 35, juntar: true };
  try { ui = { ...ui, ...JSON.parse(localStorage.getItem("dqz-ui") || "{}") }; } catch (_) { /* sin guardado previo */ }
  const guardarUi = () => { try { localStorage.setItem("dqz-ui", JSON.stringify(ui)); } catch (_) { /* nada */ } };
  const sonar = { bien: () => window.Sonido && Sonido.bien(), mal: () => window.Sonido && Sonido.mal(), aviso: () => window.Sonido && Sonido.aviso() };
  function aplicarSonido() { if (window.Sonido) Sonido.configurar({ activo: ui.sonido !== false, volumen: (+ui.volumen || 0) / 100 }); }
  aplicarSonido();
  window.__dqzEstado = S; // solo para pruebas

  // ------------------------------------------------------------------ errores
  function normalizar(e) {
    if (e && typeof e === "object" && e.codigo) return e;
    return { codigo: "interno", mensaje: "Algo salió mal adentro del programa.", detalle: String((e && e.message) || e) };
  }
  function salidasPara(e) {
    const abrir = { texto: "Elegir otro PDF", fn: elegirPdf };
    switch (e.codigo) {
      case "archivo_no_encontrado": case "archivo": case "no_es_pdf": case "pdf_ilegible":
      case "pdf_protegido": case "sin_paginas": case "sin_piezas": return [abrir];
      case "parametros": case "pieza_no_entra": return [{ texto: "Cambiar el ancho", fn: () => { $("in-ancho").focus(); $("in-ancho").select(); } }];
      case "nada_elegido": return [{ texto: "Tildar todas las piezas", fn: () => tildarTodas(true) }];
      case "ocupado": return [{ texto: "Cancelar lo que está haciendo", fn: cancelar }];
      case "exportar": case "guardar": case "archivo_en_uso": case "carpeta": case "destino_invalido":
        return [{ texto: "Probar de nuevo", fn: () => exportar(null) }, { texto: "Guardar con otro nombre", fn: guardarComo }];
      case "configuracion": return [{ texto: "Probar de nuevo", fn: () => guardarConfig({}) }];
      default: return [];
    }
  }
  function mostrarError(err, extra = []) {
    const e = normalizar(err);
    sonar.mal();
    registrarError(e);
    const cont = $("banners");
    const id = "b-" + e.codigo;
    const previo = document.getElementById(id);
    if (previo) previo.remove();
    const div = document.createElement("div");
    div.className = "banner"; div.id = id; div.setAttribute("role", "alert");
    const salidas = [...extra, ...salidasPara(e)];
    div.innerHTML = `${ic("circle-alert")}<div class="cuerpo"><div>${esc(e.mensaje)}</div>
      <div class="acciones"></div><pre hidden>${esc(e.codigo)}${e.detalle ? "\n" + esc(e.detalle) : ""}</pre></div>
      <button class="btn suave icono chico" type="button" aria-label="Cerrar este aviso" title="Cerrar">${ic("x")}</button>`;
    const acc = div.querySelector(".acciones");
    salidas.forEach((s) => {
      const b = document.createElement("button");
      b.className = "btn chico"; b.type = "button"; b.textContent = s.texto;
      b.onclick = () => { div.remove(); s.fn(); };
      acc.appendChild(b);
    });
    const det = document.createElement("button");
    det.className = "btn suave chico"; det.type = "button"; det.textContent = "Ver detalle";
    det.setAttribute("aria-expanded", "false");
    det.onclick = () => {
      const pre = div.querySelector("pre");
      pre.hidden = !pre.hidden;
      det.setAttribute("aria-expanded", String(!pre.hidden));
      det.textContent = pre.hidden ? "Ver detalle" : "Ocultar detalle";
    };
    acc.appendChild(det);
    const cop = document.createElement("button");
    cop.className = "btn suave chico"; cop.type = "button"; cop.textContent = "Copiar informe";
    cop.onclick = async () => { cop.textContent = (await copiarInforme()) ? "Informe copiado" : "No se pudo copiar"; };
    acc.appendChild(cop);
    div.querySelector(":scope > button").onclick = () => div.remove();
    cont.appendChild(div);
    return div;
  }
  // ---------------------------------------------------------- informe de errores
  const QUE_HACIA = { vacio: "sin PDF abierto", cargando: "leyendo el PDF", revisar: "revisando piezas", acomodando: "acomodando", resultado: "viendo el acomodo" };
  function registrarError(e) {
    try {
      const hacia = (QUE_HACIA[S.fase] || S.fase) + (S.exportando ? " (exportando)" : "");
      Promise.resolve(api.invoke("registrar_error", { entrada: { hacia, codigo: String(e.codigo || ""), mensaje: String(e.mensaje || ""), detalle: String(e.detalle || "") } })).catch(() => {});
    } catch (_) { /* el registro nunca rompe la app */ }
  }
  window.addEventListener("error", (ev) => registrarError({ codigo: "js", mensaje: ev.message, detalle: `${ev.filename || ""}:${ev.lineno || ""}:${ev.colno || ""}` }));
  window.addEventListener("unhandledrejection", (ev) => registrarError({ codigo: "js_promesa", mensaje: String((ev.reason && ev.reason.message) || ev.reason), detalle: String((ev.reason && ev.reason.stack) || "") }));
  function parametrosInforme() {
    const c = S.config, l = [`Pantalla: ${QUE_HACIA[S.fase] || S.fase}`];
    if (S.resumen) l.push(`PDF: ${S.nombrePdf || "(abierto)"}`, `Piezas: ${S.tildadas.size} de ${S.resumen.piezas.length}`);
    l.push(`Ancho: ${$("in-ancho").value || "—"} cm`, `Separación: ${c.separacion_cm} cm`, `Giro: ${c.giro_grados}°`, `Tiempo de búsqueda: ${c.tiempo_s} s`, `Tema: ${c.tema}`);
    if (S.resultado) l.push(`Largo del pliego: ${fmt(S.resultado.largo_mm / 10)} cm`);
    return l.join("\n");
  }
  async function textoInforme() { return api.invoke("armar_informe", { parametros: parametrosInforme() }); }
  async function copiarInforme() {
    try {
      const t = await textoInforme();
      try { await navigator.clipboard.writeText(t); }
      catch (_) {
        const ta = document.createElement("textarea"); ta.value = t; document.body.appendChild(ta); ta.select();
        const ok = document.execCommand("copy"); ta.remove(); if (!ok) throw new Error("copiar");
      }
      sonar.bien(); return true;
    } catch (_) { return false; }
  }
  function limpiarBanners() { $("banners").innerHTML = ""; }
  async function llamar(cmd, args) {
    try { return await api.invoke(cmd, args); } catch (e) { throw normalizar(e); }
  }

  // ------------------------------------------------------------------- tema
  const COL = {};
  function leerColores() {
    const cs = getComputedStyle(document.documentElement);
    for (const n of ["fondo", "panel", "panel2", "linea", "borde", "texto", "texto2", "acento", "sobre-acento", "rojo", "rojo-fondo"]) {
      COL[n] = cs.getPropertyValue("--" + n).trim();
    }
  }
  function aplicarTema(t) {
    const tema = t === "oscuro" ? "oscuro" : "claro";
    document.documentElement.dataset.tema = tema;
    try { localStorage.setItem("dqz-tema2", tema); } catch (_) { /* nada */ }
    $("t-oscuro").setAttribute("aria-pressed", String(tema === "oscuro"));
    $("t-claro").setAttribute("aria-pressed", String(tema === "claro"));
    leerColores();
    pedirDibujo();
    renderGrupos();
  }
  const HUES = [28, 48, 75, 110, 150, 335, 355, 8];
  function colorGrupo(g, alfa) {
    const claro = document.documentElement.dataset.tema === "claro";
    return `hsl(${HUES[g % HUES.length]} ${claro ? 55 : 45}% ${claro ? 38 : 62}% / ${alfa})`;
  }

  // ------------------------------------------------------------------ vista
  function pasoActual() {
    if (S.vacioPaso) return S.vacioPaso;
    return S.fase === "vacio" || S.fase === "cargando" ? "abrir" : S.fase === "revisar" ? "revisar" : "acomodar";
  }
  function vista() {
    const f = S.fase;
    if (S.vacioPaso && (f === "cargando" || f === "acomodando" || (S.vacioPaso === "revisar" ? S.resumen : S.resultado))) S.vacioPaso = null;
    const sd = !!S.vacioPaso;
    $("sin-datos").hidden = !sd;
    if (sd) pintarSinDatos();
    $("vacio").hidden = f !== "vacio" || sd;
    $("cargando").hidden = f !== "cargando";
    $("lienzo-wrap").hidden = sd || !(f === "revisar" || f === "acomodando" || f === "resultado");
    const hayPanel = !$("lienzo-wrap").hidden;
    $("p-revisar").hidden = sd || f !== "revisar";
    $("p-acomodo").hidden = sd || !(f === "acomodando" || f === "resultado");
    $("lateral").hidden = !(hayPanel && ui.lateral && !S.configAbierta);
    $("config").hidden = !S.configAbierta;
    $("b-lateral").hidden = !hayPanel;
    $("b-lateral").setAttribute("aria-pressed", String(!$("lateral").hidden));
    $("b-config").setAttribute("aria-pressed", String(S.configAbierta));
    const actual = pasoActual();
    const pasos = { abrir: $("paso-abrir"), revisar: $("paso-revisar"), acomodar: $("paso-acomodar") };
    for (const [k, b] of Object.entries(pasos)) {
      if (k === actual) b.setAttribute("aria-current", "step"); else b.removeAttribute("aria-current");
    }
    const ocupada = f === "acomodando" || f === "cargando";
    pasos.revisar.disabled = ocupada;
    pasos.acomodar.disabled = ocupada;
    pasos.abrir.disabled = f === "cargando";
    pasos.revisar.classList.toggle("hecho", !!S.resumen && actual !== "revisar" && actual !== "abrir");
    pasos.abrir.classList.toggle("hecho", !!S.resumen && actual !== "abrir");
    pasos.revisar.title = S.resumen ? "Volver a revisar las piezas" : "Revisar piezas (falta abrir un PDF)";
    pasos.acomodar.title = S.resultado ? "Ver el acomodo" : "Acomodar (todavía no hay acomodo)";
    pasos.abrir.title = "Elegir otro PDF (Ctrl+O)";
    $("pista").textContent = f === "revisar" ? "Rueda: acercar · Arrastrá para mover · Clic en una pieza: tildar" : "Rueda: acercar · Arrastrá para mover";
    pie();
    requestAnimationFrame(() => { ajustarCanvas(); pedirDibujo(); });
  }

  // -------------------------------------------------------------------- pie
  function btn(act, texto, icono, { primario = false, deshabilitado = false, cargando = false, titulo = "", atajo = "" } = {}) {
    return `<button class="btn${primario ? " primario" : ""}" type="button" data-act="${act}"${deshabilitado ? " disabled" : ""}${cargando ? ' aria-busy="true"' : ""}${titulo ? ` title="${esc(titulo)}"` : ""}>${icono ? ic(icono, cargando ? "cargando" : "") : ""}${esc(texto)}${atajo ? ` <span class="kbd">${atajo}</span>` : ""}</button>`;
  }
  function pie() {
    const f = S.fase, est = $("pie-estado"), acc = $("pie-acc");
    let html = "", estado = "";
    if (f === "vacio") estado = "Elegí un PDF para empezar.";
    else if (f === "cargando") estado = "Leyendo el PDF…";
    else if (f === "revisar") {
      const n = S.tildadas.size, m = S.resumen.piezas.length;
      estado = n === 0 ? "No hay piezas tildadas." : `${n} de ${m} piezas para acomodar`;
      html = btn("acomodar", "Acomodar", "layout-grid", { primario: true, deshabilitado: !puedeAcomodar(), titulo: n === 0 ? "Tildá al menos una pieza" : "Acomodar las piezas (Ctrl+Enter)", atajo: "Ctrl+Enter" });
    } else {
      const corriendo = f === "acomodando";
      if (S.exportando) estado = S.exportando;
      else if (S.exportado) estado = `Guardado: ${S.exportado.ruta.split(/[\\/]/).pop()} · ${fmt(S.exportado.bytes / 1e6)} MB`;
      else if (corriendo) estado = "Buscando el acomodo más corto…";
      else estado = "Listo para exportar.";
      if (S.exportado && !S.exportando) {
        html += `<span class="archivo-arrastrable" data-arrastre title="Arrastralo a otro programa">${ic("grip")}${ic("file-text")}<span>${esc(S.exportado.ruta.split(/[\\/]/).pop())}</span></span>`;
      }
      html += btn("carpeta", "Abrir carpeta", "folder-open", { deshabilitado: !S.exportado || !!S.exportando, titulo: S.exportado ? "Mostrar el archivo en el Explorador" : "Todavía no exportaste" });
      html += btn("como", "Guardar como…", "", { deshabilitado: corriendo || !!S.exportando, titulo: "Elegir dónde guardar" });
      html += btn("exportar", S.exportando ? "Exportando…" : "Exportar PDF", "file-down", { primario: true, deshabilitado: corriendo, cargando: !!S.exportando, titulo: corriendo ? "Esperá a que termine la búsqueda o cancelala" : "Exportar el PDF acomodado (Ctrl+E)", atajo: corriendo ? "" : "Ctrl+E" });
    }
    est.textContent = estado;
    acc.innerHTML = html;
  }
  $("pie-acc").addEventListener("click", (ev) => {
    const b = ev.target.closest("[data-act]");
    if (!b || b.disabled) return;
    ({ acomodar, exportar: () => exportar(null), como: guardarComo, carpeta: abrirCarpeta })[b.dataset.act]();
  });
  $("pie-acc").addEventListener("mousedown", async (ev) => {
    if (ev.button !== 0 || !ev.target.closest("[data-arrastre]") || !S.exportado) return;
    try { await llamar("arrastrar_archivo", { ruta: S.exportado.ruta }); } catch (e) { mostrarError(e); }
  });

  // ------------------------------------------------------------------ abrir
  async function elegirPdf() {
    try {
      const ruta = await llamar("elegir_pdf");
      if (ruta) abrir(ruta);
    } catch (e) { mostrarError(e); }
  }
  const ETAPAS = { leyendo: ["Leyendo el PDF…", 25], interpretando: ["Interpretando los dibujos…", 55], detectando: ["Detectando las piezas…", 85] };
  async function abrir(ruta) {
    if (!ruta) return;
    const previa = S.fase;
    const id = ++S.tokenAnalisis;
    limpiarBanners();
    S.fasePrevia = previa === "cargando" ? S.fasePrevia : previa;
    S.fase = "cargando";
    S.cargaInicio = performance.now();
    $("carg-archivo").textContent = ruta.split(/[\\/]/).pop();
    S.nombrePdf = $("carg-archivo").textContent;
    setCarga("leyendo");
    vista();
    let resumen = null, error = null;
    for (let i = 0; i < 8; i++) {
      try { resumen = await llamar("analizar", { ruta }); error = null; break; }
      catch (e) {
        error = e;
        if (e.codigo === "ocupado" && e.detalle === "analizando" && id === S.tokenAnalisis) { await espera(400); continue; }
        break;
      }
    }
    if (id !== S.tokenAnalisis) return; // la usuaria canceló (o abrió otro)
    if (error) {
      S.fase = S.resumen ? (S.resultado ? "resultado" : "revisar") : "vacio";
      vista();
      mostrarError(error);
      return;
    }
    setCarga(null, 100);
    S.resumen = resumen; S.resultado = null; S.ubic = null; S.exportado = null; S.lref = 0;
    S.tildadas = new Set(resumen.piezas.map((p) => p.id));
    S.paths = new Map(resumen.piezas.map((p) => [p.id, trazo(p.contorno)]));
    S.descartes = resumen.descartes.filter((d) => d.motivo !== "contenido").map((d) => ({ d, path: trazo(d.contorno) }));
    S.descPath = new Map(S.descartes.map(({ d, path }) => [d.id, path]));
    S.sel = new Set(); S.gruposManual = []; S.ubicDesc = null;
    // El zoom de la hoja y del pliego se recuerda entre PDFs (y entre sesiones).
    cam.pagina.manual = Math.abs(ui.relPagina - 1) > 0.01; cam.pagina.k = 0;
    cam.pliego.manual = Math.abs(ui.relPliego - 1) > 0.01; cam.pliego.k = 0;
    prepararRevisar();
    S.fase = "revisar";
    vista();
    sonar.bien();
  }
  function setCarga(etapa, pct) {
    const [txt, p] = etapa ? ETAPAS[etapa] : ["Listo", pct];
    $("carg-etapa").textContent = txt;
    $("carg-barra").setAttribute("aria-valuenow", String(p));
    $("carg-barra").firstElementChild.style.width = p + "%";
  }
  function cancelarAnalisis() {
    // El motor deja de analizar al terminar la etapa en curso; igual ignoramos su resultado.
    S.tokenAnalisis++;
    sonar.aviso();
    api.invoke("cancelar").catch(() => { /* si ya terminó, no importa */ });
    S.fase = S.resumen ? (S.resultado ? "resultado" : "revisar") : "vacio";
    vista();
  }

  // ---------------------------------------------------------------- revisar
  function prepararRevisar() {
    const r = S.resumen, c = S.config;
    const ancho = r.ancho_sugerido_cm ?? c.ultimo_ancho_cm;
    $("in-ancho").value = ancho != null ? fmt(ancho, ancho % 1 ? 1 : 0) : "";
    $("ay-ancho").textContent = r.ancho_sugerido_cm != null ? "Es el ancho del marco que encontré en el PDF." : ancho != null ? "Es el último ancho que usaste." : "Escribí el ancho del rollo.";
    validar("in-ancho", "er-ancho", anchoOk);
    $("in-sep").value = fmt(c.separacion_cm, c.separacion_cm % 1 ? 1 : 0);
    validar("in-sep", "er-sep", sepOk);
    const conMarcos = r.marcos.length > 1 && r.marco_principal != null;
    $("l-solo-marco").hidden = !conMarcos;
    $("solo-marco").checked = false;
    $("r-avisos").innerHTML = r.avisos.map((a) => `<div class="aviso">${ic("triangle-alert")}<span>${esc(a)}</span></div>`).join("");
    const det = [...(r.detalle_tecnico || []), `Análisis en ${fmt(r.segundos, 2)} s`];
    $("r-detalle").textContent = det.join("\n");
    $("r-detalle-sec").hidden = false;
    $("juntar").checked = ui.juntar !== false;
    renderGrupos();
    actualizarCuenta();
    actualizarGrupos();
  }

  // ---------------------------------------------------------------- agrupar
  // Claves de la selección: "p<id>" (pieza) o "d<id>" (descarte agrupable).
  const esPieza = (k) => k[0] === "p", idDe = (k) => +k.slice(1);
  const clavesDe = (g) => [...g.piezas.map((i) => "p" + i), ...g.descartes.map((i) => "d" + i)];
  const juntadas = () => (ui.juntar !== false && S.resumen ? S.resumen.juntadas || [] : []);
  function cajaDe(k) {
    if (esPieza(k)) return S.resumen.piezas[idDe(k)].caja;
    return S.resumen.descartes[idDe(k)].caja;
  }
  // Dos o más cosas, o un descarte solo (un dudoso que sí hay que acomodar).
  const puedeAgrupar = () => S.sel.size >= 2 || [...S.sel].some((k) => !esPieza(k));
  function agrupar() {
    if (S.fase !== "revisar" || !puedeAgrupar()) return;
    const junta = new Set(S.sel);
    const quedan = [];
    for (const g of S.gruposManual) {
      const cl = clavesDe(g);
      if (cl.some((k) => junta.has(k))) cl.forEach((k) => junta.add(k)); else quedan.push(g);
    }
    const nuevo = { piezas: [], descartes: [] };
    for (const k of junta) (esPieza(k) ? nuevo.piezas : nuevo.descartes).push(idDe(k));
    nuevo.piezas.sort((a, b) => a - b); nuevo.descartes.sort((a, b) => a - b);
    S.gruposManual = [...quedan, nuevo];
    S.sel = new Set();
    sonar.bien();
    actualizarGrupos();
  }
  function desagrupar() {
    if (S.fase !== "revisar" || !S.sel.size) return;
    const antes = S.gruposManual.length;
    S.gruposManual = S.gruposManual.filter((g) => !clavesDe(g).some((k) => S.sel.has(k)));
    if (S.gruposManual.length === antes) {
      const auto = juntadas().some((g) => g.some((i) => S.sel.has("p" + i)));
      $("g-estado").textContent = auto ? "Esas piezas se juntan solas porque se pisan: destildá «Juntar lo que está adentro de otra pieza» para separarlas." : "Lo elegido no está en ningún grupo.";
      sonar.aviso();
      return;
    }
    S.sel = new Set();
    actualizarGrupos();
  }
  function actualizarGrupos(mensaje) {
    const n = S.gruposManual.length, a = juntadas().length;
    $("b-agrupar").disabled = !puedeAgrupar();
    $("b-desagrupar").disabled = S.sel.size === 0;
    const partes = [];
    if (n) partes.push(`${n} grupo${n === 1 ? "" : "s"} a mano`);
    if (a) partes.push(`${a} juntada${a === 1 ? "" : "s"} sola${a === 1 ? "" : "s"}`);
    if (S.sel.size) partes.push(`${S.sel.size} elegida${S.sel.size === 1 ? "" : "s"}`);
    $("g-estado").textContent = mensaje || partes.join(" · ");
    pedirDibujo();
  }
  function alternarSeleccion(k) {
    S.sel.has(k) ? S.sel.delete(k) : S.sel.add(k);
    actualizarGrupos();
  }
  $("b-agrupar").onclick = agrupar;
  $("b-desagrupar").onclick = desagrupar;
  $("juntar").onchange = (e) => { ui.juntar = e.target.checked; guardarUi(); actualizarGrupos(); };
  function renderGrupos() {
    const cont = $("grupos");
    if (!S.resumen) { cont.innerHTML = ""; return; }
    const abiertos = new Set([...cont.querySelectorAll("details[open]")].map((d) => d.dataset.g));
    cont.innerHTML = S.resumen.grupos.map((g) => `
      <details class="grupo" data-g="${g.id}"${abiertos.has(String(g.id)) ? " open" : ""}>
        <summary>
          <input type="checkbox" data-grupo="${g.id}" aria-label="Grupo ${esc(g.etiqueta)}">
          <span class="muestra" style="background:${colorGrupo(g.id, 1)}"></span>
          <span class="etq num">${esc(g.etiqueta)}</span>
          <span class="exp">${ic("chevron-right")}</span>
        </summary>
        <div class="piezas">${g.piezas.map((id) => `<label class="num"><input type="checkbox" data-pieza="${id}"> ${id + 1}</label>`).join("")}</div>
      </details>`).join("");
    sincronizarCasillas();
  }
  function sincronizarCasillas() {
    if (!S.resumen) return;
    $("grupos").querySelectorAll("input[data-pieza]").forEach((i) => { i.checked = S.tildadas.has(+i.dataset.pieza); });
    for (const g of S.resumen.grupos) {
      const i = $("grupos").querySelector(`input[data-grupo="${g.id}"]`);
      if (!i) continue;
      const n = g.piezas.filter((id) => S.tildadas.has(id)).length;
      i.checked = n === g.piezas.length; i.indeterminate = n > 0 && n < g.piezas.length;
    }
  }
  function actualizarCuenta() {
    if (!S.resumen) return;
    $("r-cuenta").textContent = `${S.tildadas.size} de ${S.resumen.piezas.length}`;
    sincronizarCasillas();
    if (S.fase === "revisar") pie();
    pedirDibujo();
  }
  function tildarTodas(si) {
    if (!S.resumen) return;
    S.tildadas = new Set(si ? S.resumen.piezas.map((p) => p.id) : []);
    actualizarCuenta();
  }
  $("b-todas").onclick = () => tildarTodas(true);
  $("b-ninguna").onclick = () => tildarTodas(false);
  $("grupos").addEventListener("click", (ev) => {
    const i = ev.target.closest("input[type=checkbox]");
    if (!i) return;
    ev.stopPropagation();
    if (i.dataset.grupo != null) {
      const g = S.resumen.grupos[+i.dataset.grupo];
      g.piezas.forEach((id) => (i.checked ? S.tildadas.add(id) : S.tildadas.delete(id)));
    } else {
      i.checked ? S.tildadas.add(+i.dataset.pieza) : S.tildadas.delete(+i.dataset.pieza);
    }
    actualizarCuenta();
  });
  $("solo-marco").onchange = (ev) => {
    const r = S.resumen;
    S.tildadas = new Set(r.piezas.filter((p) => !ev.target.checked || p.marco === r.marco_principal).map((p) => p.id));
    actualizarCuenta();
  };

  // validación de campos numéricos
  const anchoOk = (v) => (Number.isFinite(v) && v >= 5 && v <= 1000 ? "" : "Poné un ancho entre 5 y 1000 cm.");
  const sepOk = (v) => (Number.isFinite(v) && v >= 0 && v <= 10 ? "" : "Tiene que estar entre 0 y 10 cm.");
  function validar(idIn, idEr, regla) {
    const inp = $(idIn), msg = regla(parseNum(inp.value));
    inp.setAttribute("aria-invalid", String(!!msg));
    inp.setAttribute("aria-describedby", idEr);
    $(idEr).hidden = !msg; $(idEr).textContent = msg;
    return !msg;
  }
  function puedeAcomodar() {
    return S.fase === "revisar" || S.fase === "resultado" ? S.tildadas.size > 0 && anchoOk(parseNum($("in-ancho").value)) === "" && sepOk(parseNum($("in-sep").value)) === "" : false;
  }
  $("in-ancho").addEventListener("input", () => { validar("in-ancho", "er-ancho", anchoOk); pie(); });
  $("in-sep").addEventListener("input", () => { validar("in-sep", "er-sep", sepOk); pie(); });
  $("in-sep").addEventListener("change", () => { if (validar("in-sep", "er-sep", sepOk)) guardarConfig({ separacion_cm: parseNum($("in-sep").value) }, false); });
  for (const id of ["in-ancho", "in-sep"]) $(id).addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.ctrlKey) e.target.blur(); });

  // ---------------------------------------------------------------- acomodar
  const FASES = { construyendo: "Armando la primera solución…", explorando: "Probando acomodos…", comprimiendo: "Afinando el largo…" };
  async function acomodar() {
    if (!puedeAcomodar()) {
      if (S.fase === "revisar" && S.tildadas.size === 0) mostrarError({ codigo: "nada_elegido", mensaje: "No hay ninguna pieza tildada para acomodar." });
      return;
    }
    limpiarBanners();
    const c = S.config;
    const parametros = {
      piezas: [...S.tildadas], ancho_cm: parseNum($("in-ancho").value), separacion_cm: parseNum($("in-sep").value),
      giro_grados: c.giro_grados, tiempo_s: c.tiempo_s, largo_max_cm: c.largo_max_cm, semilla: 0,
      grupos: S.gruposManual, juntar_adentro: ui.juntar !== false,
    };
    S.resultado = null; S.exportado = null; S.ubic = null; S.ubicDesc = null; S.largoVivo = null; S.aprovVivo = null; S.lref = 0; S.avisoMaxDado = false;
    S.anchoMm = parametros.ancho_cm * 10; S.piezasN = parametros.piezas.length;
    cam.pliego.manual = Math.abs(ui.relPliego - 1) > 0.01; cam.pliego.k = 0;
    iniciarBusqueda(parametros.tiempo_s);
    try {
      terminarBusqueda(await llamar("acomodar", { parametros }));
    } catch (e) {
      detenerReloj();
      S.fase = "revisar"; vista();
      mostrarError(e);
    }
  }
  function iniciarBusqueda(total) {
    S.fase = "acomodando"; S.totalS = total; S.avance = null; S.cancelando = false;
    S.ultAv = { seg: 0, rec: performance.now() };
    vista(); renderAcomodo();
    detenerReloj();
    S.reloj = setInterval(renderAcomodo, 100);
  }
  function detenerReloj() { clearInterval(S.reloj); S.reloj = null; }
  function terminarBusqueda(r) {
    detenerReloj();
    S.resultado = r; S.ubic = r.ubicaciones; S.ubicDesc = r.descartes || null; S.largoVivo = r.largo_mm; S.aprovVivo = r.aprovechamiento;
    S.anchoMm = r.ancho_mm; S.lref = r.largo_mm; S.exportado = null;
    S.fase = "resultado";
    if (!cam.pliego.manual) cam.pliego.k = 0;
    vista(); renderAcomodo();
    if (r.verificacion.ok) { if (r.cancelado || r.supera_largo_max) sonar.aviso(); else sonar.bien(); }
    if (!r.verificacion.ok) mostrarError({ codigo: "acomodo", mensaje: r.avisos[0] || "La verificación del acomodo encontró problemas. Revisalo antes de usarlo.", detalle: JSON.stringify(r.verificacion) });
  }
  async function buscarMas() {
    if (S.fase !== "resultado") return;
    limpiarBanners();
    const prev = S.resultado;
    iniciarBusqueda(S.config.buscar_mas_s);
    S.lref = Math.max(S.lref, prev.largo_mm);
    try { terminarBusqueda(await llamar("buscar_mas", { segundos: null })); }
    catch (e) { detenerReloj(); S.fase = "resultado"; S.resultado = prev; vista(); renderAcomodo(); mostrarError(e); }
  }
  async function cancelar() {
    if (S.fase === "cargando") return cancelarAnalisis();
    if (S.fase !== "acomodando") return;
    S.cancelando = true; renderAcomodo();
    try { await llamar("cancelar"); } catch (e) { mostrarError(e); }
  }
  api.on("acomodo:avance", (a) => {
    if (S.fase !== "acomodando") return;
    S.avance = a; S.ultAv = { seg: a.segundos, rec: performance.now() };
    S.totalS = a.segundos_total || S.totalS;
    if (a.ubicaciones) {
      S.ubic = a.ubicaciones; S.ubicDesc = a.descartes || null; S.largoVivo = a.largo_mm; S.aprovVivo = a.aprovechamiento;
      if (a.largo_mm > S.lref) { S.lref = a.largo_mm; cam.pliego.k = 0; } // recentra (con el zoom recordado si lo hay)
    }
    pedirDibujo();
  });
  api.on("analisis:etapa", (e) => { if (S.fase === "cargando") setCarga(e.etapa); });
  api.on("exportar:avance", (e) => {
    if (!S.exportando) return;
    const t = { preparando: "Preparando el PDF…", armando: "Armando el PDF…", guardando: "Guardando…", verificando: "Verificando el archivo…", listo: "Listo" }[e.etapa] || "Exportando…";
    S.exportando = `${t} ${Math.round(e.fraccion * 100)} %`;
    $("pie-estado").textContent = S.exportando;
  });
  api.on("archivo:soltado", (p) => {
    $("vacio").classList.remove("arrastrando");
    if (p.ruta) abrir(p.ruta);
    else mostrarError({ codigo: "no_es_pdf", mensaje: "Ese archivo no es un PDF. Exportá las piezas desde Corel como PDF.", detalle: (p.rutas || []).join("\n") });
  });

  function renderAcomodo() {
    const f = S.fase, corriendo = f === "acomodando", r = S.resultado;
    const largo = corriendo ? S.largoVivo : r ? r.largo_mm : null;
    const aprov = corriendo ? S.aprovVivo : r ? r.aprovechamiento : null;
    $("a-largo").textContent = largo != null ? `${fmt(largo / 10)} cm` : "—";
    $("a-aprov").textContent = aprov != null ? `${fmt(aprov * 100)} %` : "—";
    $("a-ancho").textContent = S.anchoMm ? `${fmt(S.anchoMm / 10, S.anchoMm % 10 ? 1 : 0)} cm` : "—";
    $("a-piezas").textContent = String(r ? r.piezas : S.piezasN ?? "—");
    let seg, frac;
    if (corriendo) {
      const t = S.ultAv ? S.ultAv.seg + (performance.now() - S.ultAv.rec) / 1000 : 0;
      seg = Math.min(S.totalS, t); frac = S.totalS ? seg / S.totalS : 0;
      $("a-tiempo").textContent = `${fmt(seg, 0)} de ${fmt(S.totalS, 0)} s`;
    } else {
      frac = 1;
      $("a-tiempo").textContent = r ? `${fmt(r.segundos_busqueda, 0)} s` : "—";
    }
    const barra = $("a-barra");
    barra.firstElementChild.style.width = Math.round(frac * 100) + "%";
    barra.setAttribute("aria-valuenow", String(Math.round(frac * 100)));
    barra.classList.toggle("indef", corriendo && S.largoVivo == null);
    if (barra.classList.contains("indef")) barra.firstElementChild.style.width = "";
    $("a-punto").classList.toggle("vivo", corriendo);
    $("a-fase").textContent = corriendo
      ? (S.cancelando ? "Cancelando…" : S.avance ? FASES[S.avance.fase] : FASES.construyendo)
      : r ? (r.cancelado ? "Búsqueda cancelada. Este acomodo sirve igual." : "Listo.") : "";
    $("b-cancelar").disabled = !corriendo || !!S.cancelando;
    if (corriendo && S.cancelando) $("b-cancelar").setAttribute("aria-busy", "true"); else $("b-cancelar").removeAttribute("aria-busy");
    $("b-mas").disabled = corriendo || !r;
    $("b-mas").title = corriendo ? "Esperá a que termine la búsqueda" : "Seguir buscando un acomodo más corto";
    // avisos
    const av = [];
    const max = S.config.largo_max_cm;
    if (!corriendo && r) {
      r.avisos.forEach((a) => av.push(["triangle-alert", "aviso", a]));
      if (r.verificacion.ok) av.push(["check", "aviso info", `Verificado: sin superposiciones; separación mínima ${fmt(r.verificacion.separacion_minima_mm)} mm.`]);
      else av.push(["triangle-alert", "aviso", "La verificación encontró problemas en este acomodo. Revisalo antes de usarlo."]);
    } else if (corriendo && max != null && largo != null && largo / 10 > max) {
      if (!S.avisoMaxDado) { S.avisoMaxDado = true; sonar.aviso(); }
      av.push(["triangle-alert", "aviso", `El pliego mide ${fmt(largo / 10)} cm y supera el máximo de ${fmt(max)} cm. Sigo buscando; podés exportarlo igual.`]);
    }
    $("a-avisos").innerHTML = av.map(([i, c, t]) => `<div class="${c}">${ic(i)}<span>${esc(t)}</span></div>`).join("");
    if (corriendo !== S.pieCorriendo) { S.pieCorriendo = corriendo; pie(); }
    pedirDibujo();
  }
  $("b-cancelar").onclick = cancelar;
  $("b-mas").onclick = buscarMas;
  $("b-volver").onclick = () => irA("revisar");
  $("b-cancelar-analisis").onclick = cancelarAnalisis;

  function irA(paso) {
    if (S.fase === "acomodando" || S.fase === "cargando") return;
    S.vacioPaso = null;
    if (paso === "revisar") {
      if (S.resumen) S.fase = "revisar"; else S.vacioPaso = "revisar";
      vista();
    } else if (paso === "acomodar") {
      if (S.resultado) { S.fase = "resultado"; vista(); renderAcomodo(); }
      else { S.vacioPaso = "acomodar"; vista(); }
    }
  }
  function pintarSinDatos() {
    const rev = S.vacioPaso === "revisar";
    $("sd-t").textContent = rev ? "Todavía no hay piezas para revisar" : (S.resumen ? "Todavía no acomodaste las piezas" : "Todavía no hay nada para acomodar");
    $("sd-p").textContent = rev ? "Primero elegí el PDF que exportaste de CorelDRAW." : (S.resumen ? "Revisá las piezas y tocá Acomodar." : "Primero elegí un PDF y revisá las piezas.");
    const b = $("sd-boton");
    const aRevisar = !rev && S.resumen;
    b.textContent = aRevisar ? "Ir a revisar piezas" : "Elegir PDF";
    b.onclick = aRevisar ? () => irA("revisar") : elegirPdf;
  }
  $("paso-abrir").onclick = elegirPdf;
  $("paso-revisar").onclick = () => irA("revisar");
  $("paso-acomodar").onclick = () => irA("acomodar");
  $("b-elegir").onclick = elegirPdf;

  // ---------------------------------------------------------------- exportar
  async function exportar(ruta) {
    if (S.fase !== "resultado" || S.exportando) return;
    limpiarBanners();
    S.exportando = "Preparando el PDF… 0 %"; pie();
    try {
      let inf;
      try { inf = await llamar("exportar", { ruta, sobrescribir: false }); }
      catch (e) {
        if (e.codigo !== "ya_existe") throw e;
        S.exportando = null; pie();
        const decision = await confirmarPisar(e.mensaje, e.detalle);
        if (decision === "otro") return guardarComo();
        if (decision !== "pisar") return;
        S.exportando = "Preparando el PDF… 0 %"; pie();
        inf = await llamar("exportar", { ruta, sobrescribir: true });
      }
      S.exportando = null; S.exportado = inf; pie();
      if (inf.verificacion_ok) sonar.bien();
      if (!inf.verificacion_ok) {
        mostrarError({ codigo: "exportar", mensaje: inf.avisos[0] || "El PDF se guardó, pero la verificación encontró problemas. Revisalo antes de mandarlo a imprimir.", detalle: (inf.errores_verificacion || []).join("\n") }, []);
      }
    } catch (e) {
      S.exportando = null; pie();
      mostrarError(e);
    }
  }
  function confirmarPisar(mensaje, ruta) {
    return new Promise((res) => {
      const d = $("dlg-pisar");
      $("dlg-txt").textContent = `${mensaje}${ruta ? "\n" + ruta : ""}`;
      $("dlg-txt").style.whiteSpace = "pre-wrap";
      const fin = (v) => { d.close(); res(v); };
      $("dlg-pisar-ok").onclick = () => fin("pisar");
      $("dlg-otro").onclick = () => fin("otro");
      d.onclose = () => res("cancelar");
      d.showModal();
      $("dlg-otro").focus();
    });
  }
  async function guardarComo() {
    if (S.fase !== "resultado") return;
    try {
      const s = await llamar("ruta_sugerida");
      const ruta = await llamar("elegir_destino", { sugerida: s.ruta });
      if (ruta) exportar(ruta);
    } catch (e) { mostrarError(e); }
  }
  async function abrirCarpeta() {
    if (!S.exportado) return;
    try { await llamar("mostrar_en_carpeta", { ruta: S.exportado.ruta }); } catch (e) { mostrarError(e); }
  }

  // ----------------------------------------------------------- configuración
  let tGuardado = 0;
  function mostrarEstadoGuardado(txt) {
    $("c-guardado").textContent = txt;
    clearTimeout(tGuardado);
    if (txt) tGuardado = setTimeout(() => ($("c-guardado").textContent = ""), 2500);
  }
  async function guardarConfig(patch, avisar = true) {
    const nueva = { ...S.config, ...patch };
    try {
      S.config = await llamar("guardar_configuracion", { configuracion: nueva });
      pintarConfig();
      if (avisar) mostrarEstadoGuardado("Guardado.");
    } catch (e) { mostrarError(e); }
  }
  function pintarConfig() {
    const c = S.config;
    const num = (v) => fmt(v, v % 1 ? 1 : 0);
    $("c-sep").value = num(c.separacion_cm);
    $("in-giro").value = String(c.giro_grados);
    $("c-sonido").checked = ui.sonido !== false;
    $("c-volumen").value = String(ui.volumen);
    $("c-volumen").disabled = ui.sonido === false;
    $("c-tiempo").value = String(c.tiempo_s);
    $("c-mas").value = String(c.buscar_mas_s);
    $("c-carpeta").textContent = c.carpeta_salida || "Junto al PDF original";
    $("c-lmax-on").checked = c.largo_max_cm != null;
    $("c-lmax").disabled = c.largo_max_cm == null;
    $("c-lmax").value = c.largo_max_cm != null ? num(c.largo_max_cm) : "";
    $("c-uu-on").checked = c.userunit != null;
    $("c-uu").disabled = c.userunit == null;
    $("c-uu").value = c.userunit != null ? num(c.userunit) : "";
    if (document.activeElement !== $("in-sep") && S.resumen) $("in-sep").value = num(c.separacion_cm);
    aplicarTema(c.tema);
  }
  function campoConfig(idIn, idEr, regla, aplicar) {
    const inp = $(idIn);
    inp.addEventListener("change", () => {
      const v = parseNum(inp.value);
      if (validar(idIn, idEr, regla)) guardarConfig(aplicar(v));
    });
    inp.addEventListener("input", () => validar(idIn, idEr, regla));
    inp.addEventListener("keydown", (e) => { if (e.key === "Enter") inp.blur(); });
  }
  const segOk = (v) => (Number.isFinite(v) && v >= 5 && v <= 3600 ? "" : "Poné entre 5 y 3600 segundos.");
  campoConfig("c-sep", "ce-sep", sepOk, (v) => ({ separacion_cm: v }));
  campoConfig("c-tiempo", "ce-tiempo", segOk, (v) => ({ tiempo_s: Math.round(v) }));
  campoConfig("c-mas", "ce-mas", segOk, (v) => ({ buscar_mas_s: Math.round(v) }));
  campoConfig("c-lmax", "ce-lmax", (v) => (Number.isFinite(v) && v > 0 && v <= 100000 ? "" : "Poné un largo en cm mayor que 0."), (v) => ({ largo_max_cm: v }));
  campoConfig("c-uu", "ce-uu", (v) => (Number.isFinite(v) && v >= 1 && v <= 100 ? "" : "Poné un valor entre 1 y 100."), (v) => ({ userunit: v }));
  $("c-informe-copiar").onclick = async () => { $("c-informe-estado").textContent = (await copiarInforme()) ? "Informe copiado. Pegalo en el mensaje." : "No se pudo copiar el informe."; };
  $("c-informe-guardar").onclick = async () => {
    try { const r = await api.invoke("guardar_informe", { texto: await textoInforme() }); $("c-informe-estado").textContent = r ? "Guardado." : ""; if (r) sonar.bien(); }
    catch (e) { mostrarError(e); }
  };
  $("c-sonido").onchange = (e) => { ui.sonido = e.target.checked; guardarUi(); aplicarSonido(); $("c-volumen").disabled = !ui.sonido; if (ui.sonido) sonar.aviso(); };
  $("c-volumen").onchange = (e) => { ui.volumen = +e.target.value; guardarUi(); aplicarSonido(); sonar.aviso(); };
  $("in-giro").onchange = (e) => guardarConfig({ giro_grados: +e.target.value });
  $("c-lmax-on").onchange = (e) => {
    if (!e.target.checked) guardarConfig({ largo_max_cm: null });
    else { $("c-lmax").disabled = false; $("c-lmax").value = "600"; guardarConfig({ largo_max_cm: 600 }); $("c-lmax").focus(); $("c-lmax").select(); }
  };
  $("c-uu-on").onchange = (e) => {
    if (!e.target.checked) guardarConfig({ userunit: null });
    else { $("c-uu").disabled = false; $("c-uu").value = "10"; guardarConfig({ userunit: 10 }); $("c-uu").focus(); $("c-uu").select(); }
  };
  $("c-elegir-carpeta").onclick = async () => {
    try { const r = await llamar("elegir_carpeta"); if (r) guardarConfig({ carpeta_salida: r }); } catch (e) { mostrarError(e); }
  };
  $("c-carpeta-auto").onclick = () => guardarConfig({ carpeta_salida: null });
  $("t-oscuro").onclick = () => guardarConfig({ tema: "oscuro" });
  $("t-claro").onclick = () => guardarConfig({ tema: "claro" });
  function abrirConfig(si) {
    S.configAbierta = si;
    vista();
    if (si) $("c-cerrar").focus(); else $("b-config").focus();
  }
  $("b-config").onclick = () => abrirConfig(!S.configAbierta);
  // Panel y Configuración son excluyentes: tocar uno cierra el otro en un solo clic.
  $("c-cerrar").onclick = () => abrirConfig(false);
  $("b-lateral").onclick = () => {
    if (S.configAbierta) { S.configAbierta = false; ui.lateral = true; } else ui.lateral = !ui.lateral;
    guardarUi(); vista();
  };

  // -------------------------------------------------------------- actualizar
  const act = { version: null, ocupada: false };
  function pintarAct(texto, { instalar = false, descargar = false, detalle = "", fraccion } = {}) {
    $("c-act").hidden = false;
    $("c-act-texto").textContent = texto;
    $("c-instalar").hidden = !instalar;
    $("c-descargar").hidden = !descargar;
    $("c-act-ver").hidden = !detalle;
    $("c-act-ver").textContent = "Ver detalle";
    $("c-act-ver").setAttribute("aria-expanded", "false");
    $("c-act-detalle").hidden = true;
    $("c-act-detalle").textContent = detalle;
    const barra = $("c-act-barra");
    barra.hidden = fraccion === undefined;
    barra.classList.toggle("indef", fraccion === null);
    barra.firstElementChild.style.width = fraccion == null ? "" : `${Math.round(fraccion * 100)}%`;
    if (fraccion != null) barra.setAttribute("aria-valuenow", String(Math.round(fraccion * 100)));
    else barra.removeAttribute("aria-valuenow");
  }
  function ocupadoBoton(b, si, icono) {
    b.disabled = si;
    b.setAttribute("aria-busy", String(si));
    const svg = b.querySelector("svg");
    if (svg) {
      svg.classList.toggle("cargando", si);
      svg.firstElementChild.setAttribute("href", "#i-" + (si ? "loader" : icono));
    }
  }
  // `callado`: la búsqueda del arranque no muestra nada si falla o no hay novedad.
  async function buscarActualizacion(callado = false) {
    if (act.ocupada) return;
    act.ocupada = true;
    if (!callado) { ocupadoBoton($("c-actualizar"), true, "download"); pintarAct("Buscando actualizaciones…"); }
    try {
      const nueva = await llamar("buscar_actualizacion");
      act.version = nueva ? nueva.version : null;
      $("b-nueva").hidden = !nueva;
      if (nueva && !callado) sonar.bien();
      if (nueva) pintarAct(`Hay una versión nueva (${nueva.version}).`, { instalar: true });
      else if (!callado) pintarAct("Ya tenés la última versión.");
    } catch (e) {
      if (!callado) pintarAct(e.mensaje, { descargar: true, detalle: e.detalle || e.codigo });
    } finally {
      act.ocupada = false;
      ocupadoBoton($("c-actualizar"), false, "download");
    }
  }
  async function instalarActualizacion() {
    if (act.ocupada) return;
    act.ocupada = true;
    $("c-instalar").disabled = $("c-actualizar").disabled = true;
    pintarAct(`Descargando la versión ${act.version}…`, { fraccion: null });
    try {
      await llamar("instalar_actualizacion");
      pintarAct("Instalando. DQZ se va a cerrar y volver a abrir…", { fraccion: 1 });
    } catch (e) {
      const enCurso = e.codigo === "ocupado";
      pintarAct(e.mensaje, { instalar: true, descargar: !enCurso, detalle: e.detalle || e.codigo });
    } finally {
      act.ocupada = false;
      $("c-instalar").disabled = $("c-actualizar").disabled = false;
    }
  }
  api.on("actualizacion:avance", (p) => {
    if (!act.ocupada) return;
    const pct = p.fraccion == null ? "" : ` ${Math.round(p.fraccion * 100)} %`;
    pintarAct(`Descargando la versión ${act.version}…${pct}`, { fraccion: p.fraccion });
  });
  async function abrirDescargas() {
    try { await llamar("abrir_descargas"); } catch (e) { mostrarError(e); }
  }

  // ------------------------------------------------------ revisar instalación
  function pintarChequeo(puntos) {
    const cont = $("c-chequeo");
    const mal = puntos.filter((p) => !p.ok).length;
    cont.hidden = false;
    cont.innerHTML = `<span>${mal === 0 ? "Está todo bien." : mal === 1 ? "Encontré 1 problema." : `Encontré ${mal} problemas.`}</span>
      <ul class="chequeo">${puntos.map((p) => `<li class="${p.ok ? "bien" : "mal"}">${ic(p.ok ? "check" : "x")}
        <div class="cuerpo"><b>${esc(p.nombre)}<span class="solo-voz">: ${p.ok ? "bien" : "con problema"}</span></b><span class="t-sec t-chico">${esc(p.texto)}</span>
        ${p.arreglar ? `<button class="btn chico" type="button" data-arreglar="${esc(p.arreglar.accion)}">Arreglar: ${esc(p.arreglar.texto.charAt(0).toLowerCase() + p.arreglar.texto.slice(1))}</button>` : ""}
        ${p.detalle ? `<details><summary>Ver detalle</summary><pre>${esc(p.detalle)}</pre></details>` : ""}</div></li>`).join("")}</ul>`;
  }
  async function revisarInstalacion(primeraVez = false) {
    const b = $("c-revisar");
    if (b.disabled) return;
    ocupadoBoton(b, true, "shield-check");
    if (!primeraVez) { $("c-chequeo").hidden = false; $("c-chequeo").textContent = "Revisando la instalación…"; }
    try {
      const puntos = await llamar("revisar_instalacion");
      const bien = puntos.every((p) => p.ok);
      // Solo se deja de revisar sola cuando una vez salió todo bien.
      if (bien) { try { localStorage.setItem("dqz-revisada", "1"); } catch (_) { /* nada */ } }
      if (!primeraVez || !bien) pintarChequeo(puntos);
      if (primeraVez && !bien) {
        if (!S.configAbierta) abrirConfig(true);
        $("c-chequeo").scrollIntoView({ block: "nearest" });
      }
    } catch (e) {
      if (!primeraVez) { $("c-chequeo").hidden = true; mostrarError(e); }
    } finally {
      ocupadoBoton(b, false, "shield-check");
    }
  }
  $("c-chequeo").addEventListener("click", async (ev) => {
    const b = ev.target.closest("[data-arreglar]");
    if (!b) return;
    b.disabled = true;
    const accion = b.dataset.arreglar;
    if (accion === "descargar") { await abrirDescargas(); b.disabled = false; return; }
    try {
      S.config = await llamar("arreglar_instalacion", { accion });
      pintarConfig();
      await revisarInstalacion();
    } catch (e) { b.disabled = false; mostrarError(e); }
  });
  $("c-actualizar").onclick = () => buscarActualizacion();
  $("c-revisar").onclick = () => revisarInstalacion();
  $("c-instalar").onclick = instalarActualizacion;
  $("c-descargar").onclick = abrirDescargas;
  $("c-act-ver").onclick = () => {
    const pre = $("c-act-detalle");
    pre.hidden = !pre.hidden;
    $("c-act-ver").setAttribute("aria-expanded", String(!pre.hidden));
    $("c-act-ver").textContent = pre.hidden ? "Ver detalle" : "Ocultar detalle";
  };
  $("b-nueva").onclick = () => { abrirConfig(true); $("c-act").scrollIntoView({ block: "nearest" }); };

  // ------------------------------------------------------------------ lienzo
  const cv = $("lienzo"), ctx = cv.getContext("2d");
  const cam = { pagina: { k: 0, ox: 0, oy: 0, manual: Math.abs(ui.relPagina - 1) > 0.01, fit: 1 }, pliego: { k: 0, ox: 0, oy: 0, manual: Math.abs(ui.relPliego - 1) > 0.01, fit: 1 } };
  let W = 0, H = 0, dpr = 1, rafId = 0;
  const trazo = (pts) => { const p = new Path2D(); pts.forEach(([x, y], i) => (i ? p.lineTo(x, y) : p.moveTo(x, y))); p.closePath(); return p; };
  const modo = () => (S.fase === "revisar" ? "pagina" : "pliego");
  function limites() {
    if (modo() === "pagina" && S.resumen) { const v = S.resumen.vista; return { x0: v.xmin, x1: v.xmax, y0: v.ymin, y1: v.ymax }; }
    return { x0: 0, x1: S.anchoMm || 1000, y0: 0, y1: Math.max(S.lref, S.largoVivo || 0, 100) };
  }
  function ajustarCanvas() {
    const r = cv.getBoundingClientRect();
    if (!r.width) return;
    dpr = window.devicePixelRatio || 1;
    W = r.width; H = r.height;
    const w = Math.round(W * dpr), h = Math.round(H * dpr);
    if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; }
    for (const m of ["pagina", "pliego"]) if (!cam[m].manual) cam[m].k = 0;
  }
  function ajustar(m, forzar = false) {
    const c = cam[m], lim = limites();
    const M = 28, ancho = lim.x1 - lim.x0, alto = lim.y1 - lim.y0;
    c.fit = Math.max(1e-6, Math.min((W - 2 * M) / ancho, (H - 2 * M) / alto));
    // El pliego crece mientras busca: su zoom se recuerda respecto del ancho, que no cambia.
    c.base = m === "pliego" ? Math.max(1e-6, (W - 2 * M) / ancho) : c.fit;
    if (!c.k || forzar) {
      const rel = m === "pagina" ? ui.relPagina : ui.relPliego;
      c.k = c.manual ? c.base * rel : c.fit;
      c.ox = (W - ancho * c.k) / 2; c.oy = (H - alto * c.k) / 2;
      if (c.manual && alto * c.k > H) c.oy = M;
    }
  }
  function zoomEn(px, py, factor) {
    const m = modo(), c = cam[m];
    const nk = Math.min(c.fit * 80, Math.max(c.fit * 0.15, c.k * factor));
    const f = nk / c.k;
    c.ox = px - (px - c.ox) * f; c.oy = py - (py - c.oy) * f; c.k = nk; c.manual = true;
    if (m === "pagina") ui.relPagina = c.k / c.base; else ui.relPliego = c.k / c.base;
    guardarUi(); pedirDibujo();
  }
  function mover(dx, dy) { const c = cam[modo()]; c.ox += dx; c.oy += dy; c.manual = true; pedirDibujo(); }
  function reajustar() { const m = modo(); cam[m].manual = false; cam[m].k = 0; if (m === "pagina") ui.relPagina = 1; else ui.relPliego = 1; guardarUi(); pedirDibujo(); }
  $("z-mas").onclick = () => zoomEn(W / 2, H / 2, 1.3);
  $("z-menos").onclick = () => zoomEn(W / 2, H / 2, 1 / 1.3);
  $("z-ajustar").onclick = reajustar;

  function pedirDibujo() { if (!rafId) rafId = requestAnimationFrame(() => { rafId = 0; dibujar(); }); }
  function mundoAPantalla(m, lim) { const c = cam[m]; return { k: c.k, ex: c.ox - lim.x0 * c.k, fy: c.oy + lim.y1 * c.k }; }

  function insignia(x, y, texto, tild) {
    ctx.font = "600 11px 'Segoe UI', system-ui, sans-serif";
    const tw = ctx.measureText(texto).width, w = 12 + 6 + tw + 10, h = 20;
    const x0 = Math.round(x - w / 2), y0 = Math.round(y - h / 2);
    ctx.fillStyle = COL.fondo; ctx.globalAlpha = 0.9;
    ctx.beginPath(); ctx.roundRect(x0, y0, w, h, 5); ctx.fill(); ctx.globalAlpha = 1;
    ctx.strokeStyle = COL.borde; ctx.lineWidth = 1; ctx.stroke();
    const bx = x0 + 5, by = y0 + 4;
    ctx.beginPath(); ctx.roundRect(bx, by, 12, 12, 3);
    if (tild) {
      ctx.fillStyle = COL.acento; ctx.fill();
      ctx.strokeStyle = COL["sobre-acento"]; ctx.lineWidth = 1.8;
      ctx.beginPath(); ctx.moveTo(bx + 2.5, by + 6.5); ctx.lineTo(bx + 5, by + 9); ctx.lineTo(bx + 9.5, by + 3.5); ctx.stroke();
    } else { ctx.strokeStyle = COL.texto2; ctx.lineWidth = 1.3; ctx.stroke(); }
    ctx.fillStyle = COL.texto; ctx.textBaseline = "middle"; ctx.textAlign = "left";
    ctx.fillText(texto, bx + 17, y0 + h / 2 + 0.5);
  }

  function casillita(x, y, tild) {
    const bx = Math.round(x - 7), by = Math.round(y - 7);
    ctx.beginPath(); ctx.roundRect(bx, by, 14, 14, 3);
    ctx.fillStyle = tild ? COL.acento : COL.fondo; ctx.fill();
    ctx.strokeStyle = tild ? COL.acento : COL.texto2; ctx.lineWidth = 1.3; ctx.stroke();
    if (tild) {
      ctx.strokeStyle = COL["sobre-acento"]; ctx.lineWidth = 1.8;
      ctx.beginPath(); ctx.moveTo(bx + 3, by + 7.5); ctx.lineTo(bx + 6, by + 10.5); ctx.lineTo(bx + 11, by + 4); ctx.stroke();
    }
  }

  function dibujar() {
    if (!W) ajustarCanvas();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.fillStyle = COL.fondo || "#1C1C1E";
    ctx.fillRect(0, 0, cv.width, cv.height);
    if ($("lienzo-wrap").hidden) return;
    const m = modo();
    if (m === "pagina" && !S.resumen) return;
    ajustar(m);
    const lim = limites(), { k, ex, fy } = mundoAPantalla(m, lim);
    $("z-valor").textContent = `${Math.round((k / cam[m].fit) * 100)} %`;
    const tx = (a, b, c, d, e, f) => ctx.setTransform(a, b, c, d, e, f);
    const lw = (px) => px / k;
    if (m === "pagina") {
      const r = S.resumen, pg = r.pagina;
      tx(dpr * k, 0, 0, -dpr * k, dpr * ex, dpr * fy);
      ctx.fillStyle = COL.panel; ctx.fillRect(pg.xmin, pg.ymin, pg.xmax - pg.xmin, pg.ymax - pg.ymin);
      ctx.lineWidth = lw(1); ctx.strokeStyle = COL.linea; ctx.strokeRect(pg.xmin, pg.ymin, pg.xmax - pg.xmin, pg.ymax - pg.ymin);
      for (const { d, path } of S.descartes) {
        ctx.setLineDash([lw(6), lw(5)]);
        if (d.dudoso) { ctx.fillStyle = COL["rojo-fondo"]; ctx.fill(path); ctx.strokeStyle = COL.rojo; ctx.lineWidth = lw(2); }
        else { ctx.strokeStyle = COL.borde; ctx.lineWidth = lw(1); }
        ctx.stroke(path);
      }
      ctx.setLineDash([]);
      for (const p of r.piezas) {
        const path = S.paths.get(p.id), t = S.tildadas.has(p.id);
        if (t) { ctx.fillStyle = colorGrupo(p.grupo, 0.5); ctx.fill(path); ctx.strokeStyle = colorGrupo(p.grupo, 1); ctx.lineWidth = lw(1.5); }
        else { ctx.setLineDash([lw(4), lw(4)]); ctx.strokeStyle = COL.borde; ctx.lineWidth = lw(1.2); }
        ctx.stroke(path); ctx.setLineDash([]);
        if (S.hover === p.id) { ctx.strokeStyle = COL.texto; ctx.lineWidth = lw(2.5); ctx.stroke(path); }
      }
      // Grupos: recuadro punteado (a mano, acento; solas, gris) y lo elegido.
      const enManual = new Set(S.gruposManual.flatMap((g) => g.descartes));
      for (const id of enManual) { const path = S.descPath.get(id); if (path) { ctx.fillStyle = COL["acento-suave"] || COL.panel; ctx.fill(path); } }
      const recuadro = (claves, color) => {
        let c = null;
        for (const k of claves) { const b = cajaDe(k); c = c ? { xmin: Math.min(c.xmin, b.xmin), ymin: Math.min(c.ymin, b.ymin), xmax: Math.max(c.xmax, b.xmax), ymax: Math.max(c.ymax, b.ymax) } : { ...b }; }
        if (!c) return;
        const m = lw(5);
        ctx.setLineDash([lw(7), lw(4)]); ctx.strokeStyle = color; ctx.lineWidth = lw(1.5);
        ctx.strokeRect(c.xmin - m, c.ymin - m, c.xmax - c.xmin + 2 * m, c.ymax - c.ymin + 2 * m); ctx.setLineDash([]);
      };
      for (const g of juntadas()) recuadro(g.map((i) => "p" + i), COL.texto2);
      for (const g of S.gruposManual) recuadro(clavesDe(g), COL.acento);
      for (const k of S.sel) {
        const path = esPieza(k) ? S.paths.get(idDe(k)) : S.descPath.get(idDe(k));
        if (path) { ctx.strokeStyle = COL.acento; ctx.lineWidth = lw(3); ctx.stroke(path); }
      }
      tx(dpr, 0, 0, dpr, 0, 0);
      if (S.caja) {
        const { x0, y0, x1, y1 } = S.caja;
        ctx.setLineDash([4, 3]); ctx.strokeStyle = COL.acento; ctx.lineWidth = 1;
        ctx.strokeRect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0)); ctx.setLineDash([]);
      }
      for (const p of r.piezas) {
        const cx = ex + ((p.caja.xmin + p.caja.xmax) / 2) * k, cy = fy - ((p.caja.ymin + p.caja.ymax) / 2) * k;
        const pw = (p.caja.xmax - p.caja.xmin) * k, ph = (p.caja.ymax - p.caja.ymin) * k;
        if (cx < -40 || cy < -40 || cx > W + 40 || cy > H + 40) continue;
        const txt = String(p.id + 1), bw = 12 + 6 + 7 * txt.length + 10 + 6;
        if (S.hover === p.id || (pw >= bw && ph >= 26)) insignia(cx, cy, txt, S.tildadas.has(p.id));
        else if (pw >= 18 && ph >= 18) casillita(cx, cy, S.tildadas.has(p.id)); // chica: solo la casilla; el número aparece al acercar
      }
      $("pista-modo").hidden = true;
    } else {
      const ancho = S.anchoMm || 1000;
      const largo = (S.fase === "acomodando" ? S.largoVivo : S.resultado && S.resultado.largo_mm) || S.lref || 0;
      tx(dpr * k, 0, 0, -dpr * k, dpr * ex, dpr * fy);
      if (S.lref > largo + 1) { // lo que ya se ahorró
        ctx.setLineDash([lw(6), lw(5)]); ctx.strokeStyle = COL.borde; ctx.lineWidth = lw(1);
        ctx.strokeRect(0, 0, ancho, S.lref); ctx.setLineDash([]);
      }
      ctx.fillStyle = COL.panel; ctx.fillRect(0, 0, ancho, largo);
      ctx.strokeStyle = COL.texto2; ctx.lineWidth = lw(1.5); ctx.strokeRect(0, 0, ancho, largo);
      if (S.ubic && S.resumen) {
        const a0 = dpr * k, d0 = -dpr * k, e0 = dpr * ex, f0 = dpr * fy;
        for (const u of S.ubic) {
          const [a, b, c, d, e, f] = u.matriz, path = S.paths.get(u.pieza);
          if (!path) continue;
          tx(a0 * a, d0 * b, a0 * c, d0 * d, a0 * e + e0, d0 * f + f0);
          ctx.fillStyle = colorGrupo(u.grupo, 0.55); ctx.fill(path);
          ctx.strokeStyle = colorGrupo(u.grupo, 1); ctx.lineWidth = lw(1.2); ctx.stroke(path);
        }
        for (const u of S.ubicDesc || []) {
          const [a, b, c, d, e, f] = u.matriz, path = S.descPath.get(u.descarte);
          if (!path) continue;
          tx(a0 * a, d0 * b, a0 * c, d0 * d, a0 * e + e0, d0 * f + f0);
          ctx.fillStyle = COL["acento-suave"] || COL.panel; ctx.fill(path);
          ctx.strokeStyle = COL.acento; ctx.lineWidth = lw(1.2); ctx.stroke(path);
        }
        tx(dpr, 0, 0, dpr, 0, 0);
        for (const u of S.ubic) {
          const pz = S.resumen.piezas[u.pieza], [a, b, c, d, e, f] = u.matriz;
          const x = (pz.caja.xmin + pz.caja.xmax) / 2, y = (pz.caja.ymin + pz.caja.ymax) / 2;
          const X = a * x + c * y + e, Y = b * x + d * y + f;
          const pw = (pz.caja.xmax - pz.caja.xmin) * k, ph = (pz.caja.ymax - pz.caja.ymin) * k;
          if (Math.min(pw, ph) < 26) continue;
          const sx = ex + X * k, sy = fy - Y * k;
          ctx.font = "600 12px 'Segoe UI', system-ui, sans-serif"; ctx.textAlign = "center"; ctx.textBaseline = "middle";
          ctx.fillStyle = COL.texto; ctx.fillText(String(u.pieza + 1), sx, sy);
        }
      }
      tx(dpr, 0, 0, dpr, 0, 0);
      const pm = $("pista-modo");
      pm.hidden = false; pm.className = "pista pista-panel num";
      pm.textContent = `${fmt(ancho / 10, ancho % 10 ? 1 : 0)} × ${fmt(largo / 10)} cm`;
    }
  }

  // piezas bajo el cursor
  function dentro(pts, x, y) {
    let r = false;
    for (let i = 0, j = pts.length - 1; i < pts.length; j = i++) {
      const [xi, yi] = pts[i], [xj, yj] = pts[j];
      if ((yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) r = !r;
    }
    return r;
  }
  function piezaEn(px, py) {
    if (modo() !== "pagina" || !S.resumen) return null;
    const lim = limites(), { k, ex, fy } = mundoAPantalla("pagina", lim);
    const x = (px - ex) / k, y = (fy - py) / k;
    for (let i = S.resumen.piezas.length - 1; i >= 0; i--) {
      const p = S.resumen.piezas[i], b = p.caja;
      if (x >= b.xmin && x <= b.xmax && y >= b.ymin && y <= b.ymax && dentro(p.contorno, x, y)) return p.id;
    }
    return null;
  }
  // Pieza o descarte agrupable bajo el cursor, como clave de selección.
  function claveEn(px, py) {
    const id = piezaEn(px, py);
    if (id != null) return "p" + id;
    if (modo() !== "pagina" || !S.resumen) return null;
    const lim = limites(), { k, ex, fy } = mundoAPantalla("pagina", lim);
    const x = (px - ex) / k, y = (fy - py) / k;
    for (const { d } of S.descartes) {
      const b = d.caja;
      if (d.agrupable && x >= b.xmin && x <= b.xmax && y >= b.ymin && y <= b.ymax && dentro(d.contorno, x, y)) return "d" + d.id;
    }
    return null;
  }
  function elegirEnCaja(c, sumar) {
    const lim = limites(), { k, ex, fy } = mundoAPantalla("pagina", lim);
    const xa = (Math.min(c.x0, c.x1) - ex) / k, xb = (Math.max(c.x0, c.x1) - ex) / k;
    const ya = (fy - Math.max(c.y0, c.y1)) / k, yb = (fy - Math.min(c.y0, c.y1)) / k;
    const adentro = (b) => b.xmin >= xa && b.xmax <= xb && b.ymin >= ya && b.ymax <= yb;
    if (!sumar) S.sel = new Set();
    for (const p of S.resumen.piezas) if (adentro(p.caja)) S.sel.add("p" + p.id);
    for (const { d } of S.descartes) if (d.agrupable && adentro(d.caja)) S.sel.add("d" + d.id);
    actualizarGrupos();
  }
  function alternarPieza(id) {
    S.tildadas.has(id) ? S.tildadas.delete(id) : S.tildadas.add(id);
    actualizarCuenta();
  }

  // gestos: rueda, pellizco, arrastre
  cv.addEventListener("wheel", (e) => {
    e.preventDefault();
    const r = cv.getBoundingClientRect(), px = e.clientX - r.left, py = e.clientY - r.top;
    if (e.ctrlKey) zoomEn(px, py, Math.exp(-e.deltaY * 0.01));            // pellizco del touchpad
    else if (e.shiftKey || e.deltaX !== 0) mover(-(e.shiftKey && !e.deltaX ? e.deltaY : e.deltaX), e.shiftKey && !e.deltaX ? 0 : -e.deltaY); // dos dedos
    else zoomEn(px, py, Math.exp(-e.deltaY * 0.0015));                     // rueda
  }, { passive: false });
  const punteros = new Map();
  let arrastre = null, dist0 = 0;
  cv.addEventListener("pointerdown", (e) => {
    cv.focus({ preventScroll: true });
    try { cv.setPointerCapture(e.pointerId); } catch (_) { /* puntero sintético */ }
    punteros.set(e.pointerId, { x: e.clientX, y: e.clientY });
    arrastre = { x: e.clientX, y: e.clientY, movido: false, caja: e.shiftKey && punteros.size === 1 && modo() === "pagina" && S.fase === "revisar", ctrl: e.ctrlKey || e.metaKey };
    if (punteros.size === 2) { const [a, b] = [...punteros.values()]; dist0 = Math.hypot(a.x - b.x, a.y - b.y); }
  });
  cv.addEventListener("pointermove", (e) => {
    const r = cv.getBoundingClientRect();
    if (punteros.has(e.pointerId)) {
      const prev = punteros.get(e.pointerId);
      punteros.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (punteros.size === 2) {
        const [a, b] = [...punteros.values()], d = Math.hypot(a.x - b.x, a.y - b.y);
        if (dist0) zoomEn((a.x + b.x) / 2 - r.left, (a.y + b.y) / 2 - r.top, d / dist0);
        dist0 = d; arrastre && (arrastre.movido = true); return;
      }
      if (arrastre) {
        if (!arrastre.movido && Math.hypot(e.clientX - arrastre.x, e.clientY - arrastre.y) > 4) { arrastre.movido = true; if (!arrastre.caja) cv.classList.add("moviendo"); }
        if (arrastre.movido && arrastre.caja) {
          S.caja = { x0: arrastre.x - r.left, y0: arrastre.y - r.top, x1: e.clientX - r.left, y1: e.clientY - r.top };
          pedirDibujo();
        } else if (arrastre.movido) mover(e.clientX - prev.x, e.clientY - prev.y);
      }
    } else {
      const id = piezaEn(e.clientX - r.left, e.clientY - r.top);
      if (id !== S.hover) { S.hover = id; cv.classList.toggle("sobre-pieza", id != null); pedirDibujo(); }
    }
  });
  const soltar = (e) => {
    const click = arrastre && !arrastre.movido && punteros.size === 1;
    punteros.delete(e.pointerId);
    cv.classList.remove("moviendo");
    if (S.caja) {
      if (e.type === "pointerup") elegirEnCaja(S.caja, arrastre && arrastre.ctrl);
      S.caja = null; pedirDibujo();
    } else if (click && e.type === "pointerup") {
      const r = cv.getBoundingClientRect(), px = e.clientX - r.left, py = e.clientY - r.top;
      if ((e.shiftKey || e.ctrlKey || e.metaKey) && S.fase === "revisar") {
        const k = claveEn(px, py);
        if (k) alternarSeleccion(k);
      } else {
        const id = piezaEn(px, py);
        if (id != null) alternarPieza(id);
      }
    }
    if (!punteros.size) arrastre = null;
  };
  cv.addEventListener("pointerup", soltar);
  cv.addEventListener("pointercancel", soltar);
  cv.addEventListener("pointerleave", () => { if (S.hover != null && !punteros.size) { S.hover = null; cv.classList.remove("sobre-pieza"); pedirDibujo(); } });
  cv.addEventListener("keydown", (e) => {
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    const paso = 48;
    const mapa = { "+": () => zoomEn(W / 2, H / 2, 1.3), "=": () => zoomEn(W / 2, H / 2, 1.3), "-": () => zoomEn(W / 2, H / 2, 1 / 1.3),
      "0": reajustar, ArrowLeft: () => mover(paso, 0), ArrowRight: () => mover(-paso, 0), ArrowUp: () => mover(0, paso), ArrowDown: () => mover(0, -paso) };
    if (mapa[e.key]) { e.preventDefault(); mapa[e.key](); }
  });
  new ResizeObserver(() => { ajustarCanvas(); pedirDibujo(); }).observe($("lienzo-wrap"));

  // ----------------------------------------------------------------- teclado
  document.addEventListener("keydown", (e) => {
    if (document.querySelector("dialog[open]")) return;
    const ctrl = e.ctrlKey || e.metaKey;
    if (ctrl && e.key.toLowerCase() === "o") { e.preventDefault(); if (S.fase !== "cargando") elegirPdf(); }
    else if (ctrl && e.key === "Enter") { e.preventDefault(); acomodar(); }
    else if (ctrl && e.key.toLowerCase() === "e") { e.preventDefault(); exportar(null); }
    else if (ctrl && e.key === ",") { e.preventDefault(); abrirConfig(!S.configAbierta); }
    else if (ctrl && e.key.toLowerCase() === "g" && S.fase === "revisar") { e.preventDefault(); if (e.shiftKey) desagrupar(); else agrupar(); }
    else if (e.key === "Escape") {
      if (S.fase === "acomodando" || S.fase === "cargando") cancelar();
      else if (S.configAbierta) abrirConfig(false);
    }
  });
  window.addEventListener("dragenter", () => { if (S.fase === "vacio") $("vacio").classList.add("arrastrando"); });
  window.addEventListener("dragleave", (e) => { if (!e.relatedTarget) $("vacio").classList.remove("arrastrando"); });
  window.addEventListener("drop", () => $("vacio").classList.remove("arrastrando"));

  // ------------------------------------------------------------------ inicio
  leerColores();
  aplicarTema(document.documentElement.dataset.tema);
  vista();
  window.__dqzListo = performance.now();
  (async () => {
    const cfgP = llamar("leer_configuracion").then((c) => {
      S.config = { ...CONFIG_BASE, ...c.configuracion };
      pintarConfig();
      if (c.aviso) mostrarError({ codigo: "configuracion", mensaje: c.aviso, detalle: c.ruta });
    }).catch((e) => mostrarError(e));
    llamar("estado").then((s) => { $("c-version").textContent = `DQZ ${s.version}`; }).catch(() => {});
    try {
      const inicial = await llamar("ruta_inicial");
      if (inicial) { await cfgP; abrir(inicial); }
    } catch (e) { mostrarError(e); }
    await cfgP;
    // Detrás, sin molestar: revisión del primer arranque y búsqueda de versión nueva.
    let revisada = false;
    try { revisada = localStorage.getItem("dqz-revisada") === "1"; } catch (_) { /* se revisa */ }
    if (!revisada) revisarInstalacion(true);
    buscarActualizacion(true);
  })();
})();
