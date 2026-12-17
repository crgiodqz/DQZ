// Sonidos de retroalimentación, sintetizados con Web Audio (sin archivos).
// Acorde mayor = salió bien; disminuido = salió mal; quinta justa = aviso.
// Un fallo de audio nunca rompe la app.
(function () {
  const estado = { activo: true, volumen: 0.35, ctx: null };
  // Do4 mayor: do-mi-sol. Disminuido: do-mib-solb (más grave). Aviso: do-sol.
  const ACORDES = {
    ok: { notas: [261.63, 329.63, 392.0], tipo: "sine", paso: 0.045, dur: 0.42 },
    error: { notas: [220.0, 261.63, 311.13], tipo: "triangle", paso: 0.0, dur: 0.5 },
    aviso: { notas: [293.66, 440.0], tipo: "sine", paso: 0.0, dur: 0.3 },
  };
  function contexto() {
    if (!estado.ctx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return null;
      estado.ctx = new AC();
    }
    if (estado.ctx.state === "suspended" && estado.ctx.resume) estado.ctx.resume().catch(() => {});
    return estado.ctx;
  }
  function tocar(nombre) {
    try {
      if (!estado.activo || !(estado.volumen > 0)) return false;
      const a = ACORDES[nombre];
      const ctx = contexto();
      if (!a || !ctx) return false;
      const t0 = ctx.currentTime + 0.01;
      const pico = Math.min(0.25, estado.volumen * 0.25) / a.notas.length * 1.6;
      a.notas.forEach((f, i) => {
        const o = ctx.createOscillator();
        const g = ctx.createGain();
        const t = t0 + i * a.paso;
        o.type = a.tipo;
        o.frequency.value = f;
        g.gain.setValueAtTime(0.0001, t);
        g.gain.linearRampToValueAtTime(pico, t + 0.02);
        g.gain.exponentialRampToValueAtTime(0.0001, t + a.dur);
        o.connect(g); g.connect(ctx.destination);
        o.start(t); o.stop(t + a.dur + 0.05);
      });
      return true;
    } catch (_) { return false; }
  }
  window.Sonido = {
    bien: () => tocar("ok"),
    mal: () => tocar("error"),
    aviso: () => tocar("aviso"),
    configurar({ activo, volumen } = {}) {
      if (typeof activo === "boolean") estado.activo = activo;
      if (Number.isFinite(volumen)) estado.volumen = Math.max(0, Math.min(1, volumen));
    },
    estado: () => ({ activo: estado.activo, volumen: estado.volumen }),
  };
})();
