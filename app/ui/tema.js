// Aplica el último tema usado antes del primer pintado (evita el destello).
try {
  const t = localStorage.getItem("dqz-tema");
  if (t === "claro" || t === "oscuro") document.documentElement.dataset.tema = t;
} catch (_) { /* sin almacenamiento: queda el oscuro */ }
