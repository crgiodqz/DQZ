// Única capa que habla con Tauri (ver app/CONTRATO.md).
// Si no existe window.__TAURI__ (por ejemplo al abrir index.html en un navegador),
// usa una SIMULACIÓN con datos inventados para poder probar la interfaz sola.
// Parámetros de la simulación (en la URL): ?error=sin_piezas | ?lento | ?rapido
// Actualizar e instalación: ?nueva | ?sinred | ?errorinstalar | ?falla
(function () {
  "use strict";
  const T = window.__TAURI__;
  if (T) {
    window.DQZApi = {
      simulado: false,
      invoke: (cmd, args) => T.core.invoke(cmd, args),
      on: (evento, fn) => T.event.listen(evento, (e) => fn(e.payload)),
    };
    return;
  }

  // ------------------------------------------------------------- simulación
  const qs = new URLSearchParams(location.search);
  const espera = (ms) => new Promise((r) => setTimeout(r, ms));
  const oyentes = {};
  const emitir = (ev, p) => (oyentes[ev] || []).forEach((f) => f(p));
  const err = (codigo, mensaje, detalle) => ({ codigo, mensaje, detalle: detalle ?? null });
  const FACTOR = qs.has("rapido") ? 12 : 3; // segundos simulados por segundo real

  const CONFIG0 = { separacion_cm: 0.5, giro_grados: 0, tiempo_s: 60, buscar_mas_s: 120, largo_max_cm: null,
    userunit: null, tema: "claro", ultimo_ancho_cm: null, carpeta_salida: null };
  let config = { ...CONFIG0, ...JSON.parse(localStorage.getItem("dqz-sim-config") || "{}") };

  if (qs.has("falla")) config.carpeta_salida = "D:\\No existe";

  let resumen = null, resultado = null, tarea = null, cancelarFlag = false, ultimosParametros = null;
  const exportados = new Set();
  let inicial = qs.get("pdf") || null;

  function caja(pts) {
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    return { xmin: Math.min(...xs), ymin: Math.min(...ys), xmax: Math.max(...xs), ymax: Math.max(...ys) };
  }
  function forma(tipo, w, h) {
    switch (tipo) {
      case "cuerpo": return [[0,0],[w,0],[w,.78*h],[.88*w,.97*h],[.7*w,h],[.58*w,.93*h],[.42*w,.93*h],[.3*w,h],[.12*w,.97*h],[0,.78*h]];
      case "manga": return [[.1*w,0],[.9*w,0],[w,.55*h],[.8*w,h],[.2*w,h],[0,.55*h]];
      case "redonda": return Array.from({ length: 20 }, (_, i) => [w/2 + w/2*Math.cos(i/20*2*Math.PI), h/2 + h/2*Math.sin(i/20*2*Math.PI)]);
      case "trapecio": return [[0,0],[w,0],[.8*w,h],[.2*w,h]];
      default: return [[0,0],[w,0],[w,h],[0,h]];
    }
  }
  function armarResumen(ruta) {
    const defs = [
      ["cuerpo", 460, 640, 6], ["manga", 360, 520, 8], ["redonda", 300, 300, 6],
      ["trapecio", 180, 420, 6], ["rect", 150, 150, 4],
    ];
    const frameX = 140, frameY = 120, frameW = 1570, gap = 25;
    let x = frameX + 20, y = frameY + 20, filaAlto = 0;
    const piezas = [], grupos = [];
    defs.forEach(([tipo, w, h, n], gi) => {
      const ids = [];
      for (let i = 0; i < n; i++) {
        if (x + w > frameX + frameW - 20) { x = frameX + 20; y += filaAlto + gap; filaAlto = 0; }
        const contorno = forma(tipo, w, h).map(([a, b]) => [a + x, b + y]);
        const id = piezas.length;
        piezas.push({ id, grupo: gi, contorno, area_mm2: w * h * 0.8, caja: caja(contorno), marco: 0 });
        ids.push(id);
        x += w + gap; filaAlto = Math.max(filaAlto, h);
      }
      const cm = `${w / 10}×${h / 10}`.replace(".", ",");
      grupos.push({ id: gi, nombre: cm, cantidad: n, etiqueta: `${n} × ${cm}`, piezas: ids });
    });
    const frameH = y + filaAlto + 20 - frameY;
    const marcoC = [[frameX, frameY], [frameX + frameW, frameY], [frameX + frameW, frameY + frameH], [frameX, frameY + frameH]];
    const dud = [[60, 60], [100, 60], [100, 100], [60, 100]].map(([a, b]) => [a + 1720, b + 40]);
    const vista = { xmin: 0, ymin: 0, xmax: frameX + frameW + 140, ymax: frameY + frameH + 120 };
    return {
      ruta, archivo: ruta.split(/[\\/]/).pop(), pagina: vista, vista, piezas, grupos,
      marcos: [{ id: 0, caja: caja(marcoC), ancho_mm: frameW, alto_mm: frameH, piezas: piezas.length }],
      marco_principal: 0, ancho_sugerido_cm: frameW / 10,
      descartes: [
        { id: 0, motivo: "marco", texto: "Marco del pliego", dudoso: false, agrupable: false, caja: caja(marcoC), contorno: marcoC },
        { id: 1, motivo: "sombreado", texto: "Sombreado", dudoso: true, agrupable: true, caja: caja(dud), contorno: dud },
      ],
      juntadas: [],
      dudosos: 1, area_total_mm2: piezas.reduce((s, p) => s + p.area_mm2, 0),
      avisos: ["Hay 1 contorno que no sé si es una pieza (resaltado en la vista); no se acomoda salvo que lo agrupes (Shift + clic y Agrupar)."],
      detalle_tecnico: ["simulación: 30 piezas inventadas", "1 contorno dudoso"], segundos: 0.72,
    };
  }

  function empaquetar(piezas, ancho, sep, extra, mezcla) {
    // Estantes simples. `extra` agranda la separación (búsqueda sin afinar todavía).
    const gap = sep + extra;
    const orden = piezas.slice().sort((a, b) => (b.caja.ymax - b.caja.ymin) - (a.caja.ymax - a.caja.ymin));
    if (mezcla > 0) orden.sort((a, b) => ((a.id * 7919) % 13) * mezcla - ((b.id * 7919) % 13) * mezcla + ((b.caja.ymax - b.caja.ymin) - (a.caja.ymax - a.caja.ymin)) * (1 - mezcla));
    let x = 0, y = 0, alto = 0;
    const ubic = [];
    for (const p of orden) {
      const w = p.caja.xmax - p.caja.xmin, h = p.caja.ymax - p.caja.ymin;
      if (x + w > ancho && x > 0) { x = 0; y += alto + gap; alto = 0; }
      ubic.push({ pieza: p.id, grupo: p.grupo, giro: 0, matriz: [1, 0, 0, 1, x - p.caja.xmin, y - p.caja.ymin] });
      x += w + gap; alto = Math.max(alto, h);
    }
    return { ubic, largo: y + alto };
  }

  async function correrBusqueda(segundos, desde) {
    const prm = ultimosParametros;
    const ancho = prm.ancho_cm * 10, sep = prm.separacion_cm * 10;
    const sueltas = prm.piezas ? prm.piezas.map((i) => resumen.piezas[i]) : resumen.piezas;
    // Grupos: cada grupo se empaqueta como una sola caja y todos comparten la matriz.
    const elegidas = new Set(sueltas.map((p) => p.id)), enGrupo = new Map();
    const unidades = [];
    for (const g of prm.grupos || []) {
      const ps = g.piezas.filter((i) => elegidas.has(i));
      if (!ps.length && !g.descartes.length) continue;
      const cajas = [...ps.map((i) => resumen.piezas[i].caja), ...g.descartes.map((i) => resumen.descartes[i].caja)];
      const cj = { xmin: Math.min(...cajas.map((c) => c.xmin)), ymin: Math.min(...cajas.map((c) => c.ymin)), xmax: Math.max(...cajas.map((c) => c.xmax)), ymax: Math.max(...cajas.map((c) => c.ymax)) };
      const u = { id: 10000 + unidades.length, grupo: ps.length ? resumen.piezas[ps[0]].grupo : 0, caja: cj, area_mm2: ps.reduce((s, i) => s + resumen.piezas[i].area_mm2, 0), miembros: ps, descartes: g.descartes };
      ps.forEach((i) => enGrupo.set(i, u));
      unidades.push(u);
    }
    const sel = [...sueltas.filter((p) => !enGrupo.has(p.id)), ...unidades];
    const expandir = (r) => {
      const ubic = [], desc = [];
      for (const x of r.ubic) {
        const u = unidades.find((v) => v.id === x.pieza);
        if (!u) { ubic.push(x); continue; }
        u.miembros.forEach((i) => ubic.push({ ...x, pieza: i, grupo: resumen.piezas[i].grupo }));
        u.descartes.forEach((i) => desc.push({ descarte: i, matriz: x.matriz }));
      }
      ubic.sort((a, b) => a.pieza - b.pieza);
      return { ...r, ubic, desc };
    };
    const emp = (...a) => expandir(empaquetar(...a));
    const final = emp(sel, ancho, sep, 0, 0);
    const area = sel.reduce((s, p) => s + p.area_mm2, 0);
    const t0 = performance.now();
    let mejor = desde || null, fase = "construyendo";
    cancelarFlag = false;
    emitir("acomodo:avance", { fase, segundos: 0, segundos_total: segundos, largo_mm: null, aprovechamiento: null, ubicaciones: null });
    await espera(qs.has("lento") ? 1500 : 500);
    while (!cancelarFlag) {
      const s = ((performance.now() - t0) / 1000) * FACTOR;
      if (s >= segundos) break;
      const f = Math.min(1, s / segundos);
      const nuevaFase = f < 0.1 ? "construyendo" : f < 0.7 ? "explorando" : "comprimiendo";
      const extra = desde ? 4 * (1 - f) ** 2 : 160 * (1 - f) ** 2;
      const mezcla = Math.max(0, 0.9 * (1 - f * 1.6));
      const c = emp(sel, ancho, sep, extra, mezcla);
      if (!mejor || c.largo < mejor.largo - 0.1) {
        mejor = c;
        emitir("acomodo:avance", { fase: nuevaFase, segundos: s, segundos_total: segundos, largo_mm: c.largo,
          aprovechamiento: area / (ancho * c.largo), ubicaciones: c.ubic, descartes: c.desc });
      } else if (nuevaFase !== fase) {
        emitir("acomodo:avance", { fase: nuevaFase, segundos: s, segundos_total: segundos, largo_mm: null, aprovechamiento: null, ubicaciones: null });
      }
      fase = nuevaFase;
      await espera(140);
    }
    const cancelado = cancelarFlag;
    const seg = ((performance.now() - t0) / 1000) * FACTOR;
    const mejorFinal = (!mejor || (!cancelado && mejor.largo > final.largo + 0.5)) ? final : mejor;
    const lmax = prm.largo_max_cm;
    const supera = lmax != null && mejorFinal.largo / 10 > lmax;
    const nf = (n) => n.toFixed(1).replace(".", ",");
    return {
      ancho_mm: ancho, largo_mm: mejorFinal.largo, separacion_mm: sep, giro_grados: prm.giro_grados,
      aprovechamiento: area / (ancho * mejorFinal.largo), area_piezas_mm2: area, piezas: sueltas.length,
      segundos_busqueda: seg + (resultado ? resultado.segundos_busqueda : 0), busquedas: (resultado ? resultado.busquedas : 0) + 1, cancelado,
      largo_max_mm: lmax != null ? lmax * 10 : null, supera_largo_max: supera,
      avisos: supera ? [`El pliego mide ${nf(mejorFinal.largo / 10)} cm de largo y supera el máximo de ${nf(lmax)} cm.`] : [],
      verificacion: { ok: true, superposiciones: 0, separacion_minima_mm: sep, dentro_del_ancho: true, sin_espejos: true },
      ubicaciones: mejorFinal.ubic, descartes: mejorFinal.desc || [],
    };
  }

  function ocupado() { return tarea ? err("ocupado", "Estoy terminando otra tarea. Esperá a que termine o cancelala.", tarea) : null; }

  const comandos = {
    async ruta_inicial() { const r = inicial; inicial = null; return r; },
    async elegir_pdf() { await espera(150); return "C:\\Muestras\\moldes-ejemplo.pdf"; },
    async analizar({ ruta }) {
      if (ocupado()) throw ocupado();
      tarea = "analizando";
      try {
        for (const e of ["leyendo", "interpretando", "detectando"]) {
          emitir("analisis:etapa", { etapa: e });
          await espera(qs.has("lento") ? 1200 : 250);
        }
        if (!/\.pdf$/i.test(ruta)) throw err("no_es_pdf", "Ese archivo no es un PDF. Exportá las piezas desde Corel como PDF.", ruta);
        if (qs.get("error")) throw err("sin_piezas", "No encontré piezas en este PDF. ¿Lo exportaste con las piezas como curvas?", "simulación: 0 contornos cerrados de más de 4 cm²");
        resumen = armarResumen(ruta); resultado = null;
        return resumen;
      } finally { tarea = null; }
    },
    async acomodar({ parametros }) {
      if (!resumen) throw err("sin_analisis", "Primero abrí un PDF.");
      if (ocupado()) throw ocupado();
      const ids = parametros.piezas || resumen.piezas.map((p) => p.id);
      if (!ids.length) throw err("nada_elegido", "No hay ninguna pieza tildada para acomodar.");
      if (!(parametros.ancho_cm > 0)) throw err("parametros", "Poné un ancho de rollo válido (en cm).");
      const ancho = parametros.ancho_cm * 10;
      for (const i of ids) {
        const p = resumen.piezas[i];
        if (p.caja.xmax - p.caja.xmin > ancho) throw err("pieza_no_entra", `La pieza ${((p.caja.xmax - p.caja.xmin) / 10).toFixed(0)}×${((p.caja.ymax - p.caja.ymin) / 10).toFixed(0)} no entra en ${parametros.ancho_cm} cm de ancho, ni girándola.`);
      }
      config.ultimo_ancho_cm = parametros.ancho_cm;
      tarea = "acomodando";
      ultimosParametros = { ...parametros, piezas: ids };
      resultado = null;
      try { resultado = await correrBusqueda(parametros.tiempo_s, null); return resultado; } finally { tarea = null; }
    },
    async cancelar() { cancelarFlag = true; },
    async buscar_mas({ segundos }) {
      if (!resultado) throw err("sin_resultado", "Primero acomodá las piezas.");
      if (ocupado()) throw ocupado();
      tarea = "acomodando";
      try {
        const prev = { largo: resultado.largo_mm, ubic: resultado.ubicaciones, desc: resultado.descartes };
        resultado = await correrBusqueda(segundos ?? config.buscar_mas_s, prev);
        return resultado;
      } finally { tarea = null; }
    },
    async ruta_sugerida() {
      const ruta = "C:\\Muestras\\moldes-ejemplo - acomodado.pdf";
      return { ruta, existe: exportados.has(ruta) };
    },
    async elegir_destino({ sugerida }) { await espera(150); return sugerida.replace(" - acomodado", " - acomodado 2"); },
    async exportar({ ruta, sobrescribir }) {
      if (!resultado) throw err("sin_resultado", "Primero acomodá las piezas.");
      if (ocupado()) throw ocupado();
      const destino = ruta || (await comandos.ruta_sugerida()).ruta;
      if (exportados.has(destino) && !sobrescribir) throw err("ya_existe", "Ya hay un archivo con ese nombre. ¿Lo reemplazo?", destino);
      if (qs.get("error") === "exportar") throw err("archivo_en_uso", "No pude guardar el PDF: puede que esté abierto en otro programa. Cerralo y probá de nuevo.", "simulación");
      tarea = "exportando";
      try {
        const etapas = ["preparando", "armando", "guardando", "verificando"];
        for (let i = 0; i < etapas.length; i++) {
          emitir("exportar:avance", { etapa: etapas[i], fraccion: i / 4 });
          await espera(220);
        }
        emitir("exportar:avance", { etapa: "listo", fraccion: 1 });
        exportados.add(destino);
        return { ruta: destino, bytes: 41700000, segundos: 1.1, ancho_mm: resultado.ancho_mm, largo_mm: resultado.largo_mm,
          userunit: config.userunit, verificacion_ok: true, errores_verificacion: [], avisos: [] };
      } finally { tarea = null; }
    },
    async mostrar_en_carpeta() {},
    async abrir_carpeta() {},
    async arrastrar_archivo() { return "cancelado"; },
    async leer_configuracion() { return { configuracion: { ...config }, ruta: "C:\\Usuario\\AppData\\DQZ\\configuracion.json", aviso: null }; },
    async guardar_configuracion({ configuracion }) {
      config = { ...CONFIG0, ...configuracion };
      localStorage.setItem("dqz-sim-config", JSON.stringify(config));
      return { ...config };
    },
    async registrar_error({ entrada }) {
      const l = JSON.parse(localStorage.getItem("dqz-sim-errores") || "[]");
      l.push({ ...entrada, fecha: new Date().toISOString(), version: "sim" });
      localStorage.setItem("dqz-sim-errores", JSON.stringify(l.slice(-50)));
    },
    async armar_informe({ parametros }) {
      const l = JSON.parse(localStorage.getItem("dqz-sim-errores") || "[]").slice(-8);
      return `Informe de DQZ\nVersión: simulador\nWindows: (navegador)\n\nParámetros:\n${parametros || "(sin datos)"}\n\nÚltimos errores:\n` +
        (l.length ? l.map((e) => `- ${e.fecha} [${e.codigo}] ${e.mensaje} · ${e.hacia}`).join("\n") : "(ninguno)") + "\n";
    },
    async guardar_informe() { return null; },
    async elegir_carpeta() { await espera(150); return "C:\\Muestras\\Salida"; },
    async buscar_actualizacion() {
      await espera(300);
      if (qs.has("sinred")) throw err("actualizar", "No pude buscar actualizaciones. Revisá la conexión a internet.", "simulación: sin conexión");
      return qs.has("nueva") || qs.has("errorinstalar") ? { version: "0.2.0" } : null;
    },
    async instalar_actualizacion() {
      for (let i = 1; i <= 5; i++) { await espera(150); emitir("actualizacion:avance", { fraccion: i / 5 }); }
      if (qs.has("errorinstalar")) throw err("actualizar", "No se pudo actualizar. DQZ sigue como estaba.", "simulación: firma inválida");
    },
    async abrir_descargas() {},
    async revisar_instalacion() {
      await espera(600);
      const falla = qs.has("falla") && config.carpeta_salida !== null;
      const bien = (nombre, texto) => ({ nombre, ok: true, texto, detalle: null, arreglar: null });
      return [
        bien("Versión", "DQZ 0.1.0 (simulación)"),
        bien("WebView2", "Instalado (simulado)"),
        bien("Configuración", "Se puede guardar"),
        falla
          ? { nombre: "Carpeta de salida", ok: false, texto: `No puedo guardar en ${config.carpeta_salida}.`, detalle: "simulación: la carpeta no existe",
              arreglar: { accion: "carpeta_por_defecto", texto: "Usar la carpeta del PDF" } }
          : bien("Carpeta de salida", "Cada PDF se guarda junto al original"),
        bien("Motor", "Leyó, acomodó y exportó un PDF de prueba"),
      ];
    },
    async arreglar_instalacion({ accion }) {
      config = accion === "carpeta_por_defecto" ? { ...config, carpeta_salida: null } : { ...CONFIG0 };
      localStorage.setItem("dqz-sim-config", JSON.stringify(config));
      return { ...config };
    },
    async estado() { return { version: "0.1.0 (simulación)", motor: "simulado", tarea, analisis: resumen, resultado }; },
  };

  window.DQZApi = {
    simulado: true,
    invoke: async (cmd, args) => {
      if (!comandos[cmd]) throw err("interno", "Algo salió mal adentro del programa.", `comando desconocido: ${cmd}`);
      return comandos[cmd](args || {});
    },
    on: (ev, fn) => { (oyentes[ev] ||= []).push(fn); return Promise.resolve(() => {}); },
  };
  // En el navegador no hay soltar nativo: simulamos el evento con un archivo soltado.
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => {
    e.preventDefault();
    const f = e.dataTransfer && e.dataTransfer.files[0];
    const ruta = f ? "C:\\Muestras\\" + f.name : null;
    emitir("archivo:soltado", { ruta: ruta && /\.pdf$/i.test(ruta) ? ruta : null, rutas: ruta ? [ruta] : [] });
  });
  window.__simularSoltar = (nombre) => emitir("archivo:soltado", { ruta: "C:\\Muestras\\" + nombre, rutas: ["C:\\Muestras\\" + nombre] });
})();
