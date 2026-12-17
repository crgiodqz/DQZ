//! API de alto nivel para la app (contrato en `app/CONTRATO.md`).
//!
//! [`analizar`] lee el PDF una sola vez y guarda todo en un [`Analisis`] que
//! la app conserva en memoria entre pasos. [`Analisis::preparar`] arma un
//! [`Acomodador`] con las piezas tildadas; [`Acomodador::buscar`] busca con
//! avance en vivo y cancelación, y se puede volver a llamar para "buscar más"
//! (sigue desde el mejor resultado). [`exportar`] escribe y verifica el PDF.
//!
//! Unidades: lo que la usuaria escribe (parámetros, configuración) va en cm;
//! la geometría y los resultados, en mm. Las coordenadas de página tienen el
//! origen abajo a la izquierda e `y` hacia arriba, como en el PDF.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lopdf::Document;
use serde::{Deserialize, Serialize};

use crate::acomodo::{self, Acomodo, Avance, Busqueda, Fase, OpcionesAcomodo};
use crate::config::Configuracion;
use crate::geom::{self, Matriz};
use crate::pdf_in::{self, Caja, Pagina, Punto};
use crate::pdf_out::{self, Colocacion, OpcionesSalida};
use crate::piezas::{self, Deteccion, Motivo, Opciones, Pieza};
use crate::{verificar, verificar_salida};

/// Error para mostrar: `mensaje` es para la usuaria; `detalle`, técnico.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ErrorDqz {
    pub codigo: String,
    pub mensaje: String,
    pub detalle: String,
}

impl ErrorDqz {
    pub fn nuevo(codigo: &str, mensaje: &str, detalle: impl Into<String>) -> Self {
        ErrorDqz { codigo: codigo.into(), mensaje: mensaje.into(), detalle: detalle.into() }
    }
}

impl std::fmt::Display for ErrorDqz {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}: {})", self.mensaje, self.codigo, self.detalle)
    }
}

impl std::error::Error for ErrorDqz {}

// ---------------------------------------------------------------- análisis

#[derive(Clone, Debug, Serialize)]
pub struct PiezaVista {
    /// Identificador de la pieza (se usa para tildar/destildar y en los resultados).
    pub id: usize,
    /// Índice en [`Resumen::grupos`].
    pub grupo: usize,
    /// Contorno simplificado para dibujar, en mm de página: `[[x, y], ...]`.
    pub contorno: Vec<[f64; 2]>,
    pub area_mm2: f64,
    pub caja: Caja,
    /// Índice en [`Resumen::marcos`] del marco que la contiene.
    pub marco: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GrupoVista {
    pub id: usize,
    /// Tamaño de la caja en cm, por ejemplo "56×80".
    pub nombre: String,
    pub cantidad: usize,
    /// Para mostrar: "12 × 56×80".
    pub etiqueta: String,
    /// Ids de las piezas del grupo.
    pub piezas: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MarcoVista {
    pub id: usize,
    pub caja: Caja,
    pub ancho_mm: f64,
    pub alto_mm: f64,
    /// Piezas adentro.
    pub piezas: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct DescarteVista {
    /// Índice (se usa en [`GrupoManual::descartes`]).
    pub id: usize,
    /// Se puede meter en un grupo (todo menos el marco y lo que ya es
    /// parte del diseño de una pieza).
    pub agrupable: bool,
    /// `marco`, `muy_grande`, `recorte_de_imagen`, `rebanadas`, `sombreado` o `contenido`.
    pub motivo: &'static str,
    /// Motivo en palabras.
    pub texto: &'static str,
    /// No es seguro que no sea pieza: mostrarlo resaltado.
    pub dudoso: bool,
    pub caja: Caja,
    pub contorno: Vec<[f64; 2]>,
}

/// Todo lo que la interfaz necesita para la vista de revisión.
#[derive(Clone, Debug, Serialize)]
pub struct Resumen {
    pub ruta: String,
    pub archivo: String,
    /// MediaBox en mm.
    pub pagina: Caja,
    /// Caja de todo lo que hay que dibujar (puede salirse de la página).
    pub vista: Caja,
    pub piezas: Vec<PiezaVista>,
    pub grupos: Vec<GrupoVista>,
    pub marcos: Vec<MarcoVista>,
    /// Marco con más piezas adentro.
    pub marco_principal: Option<usize>,
    /// Ancho del marco principal (pista para el ancho del rollo), en cm.
    pub ancho_sugerido_cm: Option<f64>,
    pub descartes: Vec<DescarteVista>,
    /// Piezas encimadas que se acomodan juntas si `juntar_adentro` (ids, de
    /// a 2 o más).
    pub juntadas: Vec<Vec<usize>>,
    pub dudosos: usize,
    pub area_total_mm2: f64,
    /// Avisos para la usuaria.
    pub avisos: Vec<String>,
    /// Advertencias técnicas de la lectura.
    pub detalle_tecnico: Vec<String>,
    pub segundos: f64,
}

/// Un PDF leído y analizado. Se guarda en memoria entre pasos.
pub struct Analisis {
    ruta: PathBuf,
    doc: Document,
    pagina: Pagina,
    det: Deteccion,
    resumen: Resumen,
}

fn motivo(m: Motivo) -> (&'static str, &'static str) {
    match m {
        Motivo::Marco => ("marco", "Marco del pliego"),
        Motivo::MuyGrande => ("muy_grande", "Demasiado grande para ser una pieza"),
        Motivo::RecorteDeImagen => ("recorte_de_imagen", "Imagen o recorte suelto"),
        Motivo::Rebanadas => ("rebanadas", "Degradé hecho con rebanadas"),
        Motivo::Sombreado => ("sombreado", "Relleno de degradé sin contorno"),
        Motivo::Contenido => ("contenido", "Parte del diseño de una pieza"),
    }
}

fn agrupable(det: &Deteccion, d: &piezas::Descarte) -> bool {
    d.motivo != Motivo::Marco && !pdf_out::descarte_va_con_pieza(det, d)
}

fn para_dibujar(c: &[Punto], tol: f64) -> Vec<[f64; 2]> {
    let r = |v: f64| (v * 100.0).round() / 100.0;
    geom::simplificar(c, tol).iter().map(|p| [r(p.x), r(p.y)]).collect()
}

fn error_lectura(e: impl std::fmt::Display) -> ErrorDqz {
    ErrorDqz::nuevo(
        "pdf_ilegible",
        "No pude leer este PDF. Probá exportarlo de nuevo desde Corel.",
        e.to_string(),
    )
}

/// Lee y analiza el PDF. `etapa` recibe "leyendo", "interpretando" y "detectando".
pub fn analizar(ruta: &Path, etapa: impl FnMut(&str)) -> Result<Analisis, ErrorDqz> {
    analizar_cancelable(ruta, &AtomicBool::new(false), etapa)
}

/// Como [`analizar`], pero deja de trabajar (error `cancelado`) si `cancelar` se pone
/// en `true`. Se mira entre etapas, así que corta en lo que tarda la etapa en curso.
pub fn analizar_cancelable(
    ruta: &Path,
    cancelar: &AtomicBool,
    mut etapa: impl FnMut(&str),
) -> Result<Analisis, ErrorDqz> {
    let cortar = || -> Result<(), ErrorDqz> {
        if cancelar.load(Ordering::Relaxed) {
            Err(ErrorDqz::nuevo("cancelado", "Se canceló el análisis.", ""))
        } else {
            Ok(())
        }
    };
    let inicio = Instant::now();
    cortar()?;
    etapa("leyendo");
    let datos = fs::read(ruta).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ErrorDqz::nuevo(
                "archivo_no_encontrado",
                "No encuentro ese archivo. ¿Lo moviste o le cambiaste el nombre?",
                format!("{}: {e}", ruta.display()),
            )
        } else {
            ErrorDqz::nuevo("archivo", "No pude abrir ese archivo.", format!("{}: {e}", ruta.display()))
        }
    })?;
    if !datos[..datos.len().min(1024)].windows(4).any(|w| w == b"%PDF") {
        return Err(ErrorDqz::nuevo(
            "no_es_pdf",
            "Ese archivo no es un PDF. Exportá las piezas desde Corel como PDF.",
            format!("{}: no empieza con %PDF", ruta.display()),
        ));
    }
    let doc = Document::load_mem(&datos).map_err(error_lectura)?;
    drop(datos);
    if doc.is_encrypted() || doc.trailer.has(b"Encrypt") {
        return Err(ErrorDqz::nuevo(
            "pdf_protegido",
            "Este PDF está protegido. Exportalo de nuevo desde Corel sin contraseña ni protección.",
            "el PDF tiene /Encrypt",
        ));
    }
    cortar()?;
    etapa("interpretando");
    let pagina = pdf_in::leer_documento(&doc).map_err(|e| match e {
        pdf_in::ErrorPdf::SinPaginas => {
            ErrorDqz::nuevo("sin_paginas", "El PDF está vacío: no tiene páginas.", e.to_string())
        }
        _ => error_lectura(e),
    })?;
    cortar()?;
    etapa("detectando");
    let op = Opciones::default();
    let det = piezas::detectar(&pagina, &op);
    cortar()?;
    if det.piezas.is_empty() {
        return Err(ErrorDqz::nuevo(
            "sin_piezas",
            "No encontré piezas en este PDF. ¿Lo exportaste con las piezas como curvas?",
            format!(
                "{} objetos pintados, {} descartes",
                pagina.objetos.len(),
                det.descartes.len()
            ),
        ));
    }
    let (grupos, _) = piezas::agrupar(&det.piezas, &op);
    let mut grupo_de = vec![0; det.piezas.len()];
    for g in &grupos {
        for &m in &g.miembros {
            grupo_de[m] = g.id;
        }
    }
    let principal = piezas::marco_principal(&det);
    let mut vista = pagina.mediabox;
    for p in &det.piezas {
        vista = vista.union(&p.caja);
    }
    for d in &det.descartes {
        vista = vista.union(&d.caja);
    }
    let mut avisos = Vec::new();
    let paginas = doc.get_pages().len();
    if paginas > 1 {
        avisos.push(format!("El PDF tiene {paginas} páginas: solo se usa la primera."));
    }
    let dudosos = det.dudosos().count();
    if dudosos > 0 {
        avisos.push(format!(
            "Hay {dudosos} contorno{} que no sé si {} pieza{} (resaltado{} en la vista); no se acomoda{} salvo que l{} agrupes (Shift + clic y Agrupar).",
            if dudosos == 1 { "" } else { "s" },
            if dudosos == 1 { "es" } else { "son" },
            if dudosos == 1 { "" } else { "s" },
            if dudosos == 1 { "" } else { "s" },
            if dudosos == 1 { "" } else { "n" },
            if dudosos == 1 { "o" } else { "os" },
        ));
    }
    let resumen = Resumen {
        ruta: ruta.display().to_string(),
        archivo: ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        pagina: pagina.mediabox,
        vista,
        piezas: det
            .piezas
            .iter()
            .map(|p| PiezaVista {
                id: p.id,
                grupo: grupo_de[p.id],
                contorno: para_dibujar(&p.contorno, 0.3),
                area_mm2: p.area,
                caja: p.caja,
                marco: p.marco,
            })
            .collect(),
        grupos: grupos
            .iter()
            .map(|g| GrupoVista {
                id: g.id,
                nombre: g.nombre.clone(),
                cantidad: g.miembros.len(),
                etiqueta: format!("{} × {}", g.miembros.len(), g.nombre),
                piezas: g.miembros.clone(),
            })
            .collect(),
        marcos: det
            .marcos
            .iter()
            .enumerate()
            .map(|(i, m)| MarcoVista {
                id: i,
                caja: m.caja,
                ancho_mm: m.caja.ancho(),
                alto_mm: m.caja.alto(),
                piezas: det.piezas.iter().filter(|p| p.marco == Some(i)).count(),
            })
            .collect(),
        marco_principal: principal,
        ancho_sugerido_cm: principal.map(|m| (det.marcos[m].caja.ancho() / 10.0 * 10.0).round() / 10.0),
        descartes: det
            .descartes
            .iter()
            .enumerate()
            .map(|(id, d)| {
                let (codigo, texto) = motivo(d.motivo);
                DescarteVista {
                    id,
                    agrupable: agrupable(&det, d),
                    motivo: codigo,
                    texto,
                    dudoso: d.dudoso,
                    caja: d.caja,
                    contorno: para_dibujar(&d.contorno, 1.0),
                }
            })
            .collect(),
        juntadas: piezas::juntar_encimadas(&det.piezas),
        dudosos,
        area_total_mm2: det.piezas.iter().map(|p| p.area).sum(),
        avisos,
        detalle_tecnico: pagina.advertencias.clone(),
        segundos: inicio.elapsed().as_secs_f64(),
    };
    Ok(Analisis { ruta: ruta.to_path_buf(), doc, pagina, det, resumen })
}

// ----------------------------------------------------------------- acomodo

/// Lo que pide la interfaz para acomodar (medidas en cm).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ParametrosAcomodo {
    /// Ids de las piezas tildadas; `null` = todas.
    pub piezas: Option<Vec<usize>>,
    pub ancho_cm: f64,
    pub separacion_cm: f64,
    pub giro_grados: f64,
    pub tiempo_s: f64,
    pub largo_max_cm: Option<f64>,
    pub semilla: u64,
    /// Grupos armados a mano: se acomodan como una sola pieza.
    pub grupos: Vec<GrupoManual>,
    /// Acomodar juntas las piezas encimadas ([`Resumen::juntadas`]).
    pub juntar_adentro: bool,
}

/// Piezas (ids de [`PiezaVista`]) y descartes (ids de [`DescarteVista`])
/// que se mueven juntos, conservando sus posiciones.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GrupoManual {
    pub piezas: Vec<usize>,
    pub descartes: Vec<usize>,
}

/// Lo que se acomoda como una sola cosa.
#[derive(Clone, Debug, Default)]
struct Unidad {
    piezas: Vec<usize>,
    descartes: Vec<usize>,
}

impl Default for ParametrosAcomodo {
    fn default() -> Self {
        let c = Configuracion::default();
        ParametrosAcomodo {
            piezas: None,
            ancho_cm: f64::NAN,
            separacion_cm: c.separacion_cm,
            giro_grados: c.giro_grados,
            tiempo_s: c.tiempo_s,
            largo_max_cm: None,
            semilla: 0,
            grupos: Vec::new(),
            juntar_adentro: true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct UbicacionVista {
    /// Id de la pieza (el de [`PiezaVista::id`]).
    pub pieza: usize,
    /// Grupo de la pieza en [`Resumen::grupos`].
    pub grupo: usize,
    /// Giro en grados (antihorario).
    pub giro: f64,
    /// Matriz `[a, b, c, d, e, f]` de mm de página a mm del pliego:
    /// `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
    pub matriz: Matriz,
}

/// Un descarte metido en un grupo, ubicado con su grupo.
#[derive(Clone, Debug, Serialize)]
pub struct DescarteUbicado {
    /// Id de [`DescarteVista`].
    pub descarte: usize,
    pub matriz: Matriz,
}

#[derive(Clone, Debug, Serialize)]
pub struct VerificacionVista {
    pub ok: bool,
    pub superposiciones: usize,
    /// Distancia mínima medida entre contornos reales, en mm.
    pub separacion_minima_mm: f64,
    pub dentro_del_ancho: bool,
    pub sin_espejos: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResultadoVista {
    pub ancho_mm: f64,
    pub largo_mm: f64,
    pub separacion_mm: f64,
    pub giro_grados: f64,
    /// Área de las piezas sobre ancho × largo (0 a 1).
    pub aprovechamiento: f64,
    pub area_piezas_mm2: f64,
    pub piezas: usize,
    /// Segundos de búsqueda acumulados (contando "buscar más").
    pub segundos_busqueda: f64,
    /// Búsquedas hechas (1 + veces que se tocó "buscar más").
    pub busquedas: u32,
    /// La última búsqueda se cortó con "cancelar" (el resultado igual es válido).
    pub cancelado: bool,
    pub largo_max_mm: Option<f64>,
    pub supera_largo_max: bool,
    pub avisos: Vec<String>,
    pub verificacion: VerificacionVista,
    pub ubicaciones: Vec<UbicacionVista>,
    /// Descartes que van con algún grupo.
    pub descartes: Vec<DescarteUbicado>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AvanceVista {
    /// `construyendo`, `explorando` o `comprimiendo`.
    pub fase: Fase,
    pub segundos: f64,
    pub segundos_total: f64,
    /// Solo en las mejoras: el nuevo largo y las posiciones de todas las piezas.
    pub largo_mm: Option<f64>,
    pub aprovechamiento: Option<f64>,
    pub ubicaciones: Option<Vec<UbicacionVista>>,
    pub descartes: Option<Vec<DescarteUbicado>>,
}

/// Búsqueda en curso sobre un [`Analisis`]; se guarda para "buscar más" y exportar.
pub struct Acomodador {
    busqueda: Busqueda,
    /// Ids de las piezas que se acomodan, ordenados.
    ids: Vec<usize>,
    /// `unidades[i]` = lo que mueve la pieza `i` de la búsqueda.
    unidades: Vec<Unidad>,
    /// Grupo (del resumen) de cada pieza, por id.
    grupo_de: Vec<usize>,
    largo_max_mm: Option<f64>,
    busquedas: u32,
    ultimo: Option<ResultadoVista>,
}

fn error_parametros(mensaje: &str, detalle: impl Into<String>) -> ErrorDqz {
    ErrorDqz::nuevo("parametros", mensaje, detalle)
}

/// Extensión de un polígono a lo ancho del pliego (`x`) después de girarlo.
fn extension_x(pol: &[Punto], grados: f64) -> f64 {
    let (s, c) = grados.to_radians().sin_cos();
    let (mut a, mut b) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in pol {
        let x = c * p.x - s * p.y;
        a = a.min(x);
        b = b.max(x);
    }
    b - a
}

impl Analisis {
    pub fn resumen(&self) -> &Resumen {
        &self.resumen
    }

    pub fn ruta(&self) -> &Path {
        &self.ruta
    }

    /// Ruta sugerida para el PDF de salida: "<nombre> - acomodado.pdf" en la
    /// carpeta de salida de la configuración o, si no hay, junto al original.
    pub fn ruta_sugerida(&self, carpeta: Option<&Path>) -> PathBuf {
        let base = self.ruta.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "DQZ".into());
        let dir = carpeta
            .map(Path::to_path_buf)
            .or_else(|| self.ruta.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        dir.join(format!("{base} - acomodado.pdf"))
    }

    /// Junta las piezas tildadas en lo que se acomoda: los grupos a mano, las
    /// encimadas (si se pidió) y el resto de a una. Orden estable por la
    /// primera pieza (o descarte) de cada unidad.
    fn unidades(&self, ids: &[usize], p: &ParametrosAcomodo) -> Result<Vec<Unidad>, ErrorDqz> {
        let (n, nd) = (self.det.piezas.len(), self.det.descartes.len());
        // Nodos: piezas 0..n, descartes n..n+nd.
        let mut padre: Vec<usize> = (0..n + nd).collect();
        fn raiz(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        let mut unir = |a: usize, b: usize| {
            let (ra, rb) = (raiz(&mut padre, a), raiz(&mut padre, b));
            if ra != rb {
                padre[rb.max(ra)] = ra.min(rb);
            }
        };
        let tildada = |i: usize| ids.binary_search(&i).is_ok();
        let mut usados = vec![false; n + nd];
        for i in ids {
            usados[*i] = true;
        }
        for g in &p.grupos {
            if let Some(&malo) = g.piezas.iter().find(|&&i| i >= n) {
                return Err(error_parametros("Un grupo tiene una pieza que no existe.", format!("pieza {malo} de {n}")));
            }
            if let Some(&malo) = g.descartes.iter().find(|&&d| d >= nd || !agrupable(&self.det, &self.det.descartes[d])) {
                return Err(error_parametros("Un grupo tiene algo que no se puede agrupar.", format!("descarte {malo}")));
            }
            let miembros: Vec<usize> = g
                .piezas
                .iter()
                .copied()
                .filter(|&i| tildada(i))
                .chain(g.descartes.iter().map(|&d| n + d))
                .collect();
            for &m in &miembros {
                usados[m] = true;
            }
            for w in miembros.windows(2) {
                unir(w[0], w[1]);
            }
        }
        if p.juntar_adentro {
            for g in &self.resumen.juntadas {
                let miembros: Vec<usize> = g.iter().copied().filter(|&i| tildada(i)).collect();
                for w in miembros.windows(2) {
                    unir(w[0], w[1]);
                }
            }
        }
        let mut por_raiz: std::collections::BTreeMap<usize, Unidad> = Default::default();
        for i in (0..n + nd).filter(|&i| usados[i]) {
            let u = por_raiz.entry(raiz(&mut padre, i)).or_default();
            if i < n {
                u.piezas.push(i);
            } else {
                u.descartes.push(i - n);
            }
        }
        Ok(por_raiz.into_values().collect())
    }

    /// La pieza que ve el acomodo para una unidad: la misma pieza si va sola;
    /// si no, una con el contorno conjunto ([`geom::contorno_conjunto`]), el
    /// área real sumada y el trazo más grueso.
    fn pieza_de(&self, u: &Unidad) -> Pieza {
        if u.piezas.len() == 1 && u.descartes.is_empty() {
            return self.det.piezas[u.piezas[0]].clone();
        }
        let piezas = u.piezas.iter().map(|&i| &self.det.piezas[i]);
        let descartes = u.descartes.iter().map(|&d| &self.det.descartes[d]);
        // Los descartes se recortan con medio milímetro de margen (pdf_out).
        let agrandados: Vec<Vec<Punto>> = descartes
            .clone()
            .map(|d| geom::agrandar(&d.contorno, 0.5).unwrap_or_else(|| d.contorno.clone()))
            .collect();
        let grosor = piezas.clone().map(|p| p.grosor).fold(0.0, f64::max);
        // Cada pieza agrandada por la diferencia con el trazo más grueso, así
        // `forma_para_acomodar` (que suma medio trazo) las cubre a todas.
        let ajustadas: Vec<Vec<Punto>> = piezas
            .clone()
            .map(|p| {
                let extra = (grosor - p.grosor) / 2.0;
                if extra > 0.0 {
                    geom::agrandar(&p.contorno, extra).unwrap_or_else(|| p.contorno.clone())
                } else {
                    p.contorno.clone()
                }
            })
            .collect();
        let polis: Vec<&[Punto]> = ajustadas.iter().chain(&agrandados).map(|v| &v[..]).collect();
        let contorno = geom::contorno_conjunto(&polis);
        let caja = geom::caja(&contorno);
        Pieza {
            id: u.piezas.first().copied().unwrap_or(usize::MAX),
            area: piezas.clone().map(|p| p.area).sum::<f64>() + descartes.map(|d| d.area).sum::<f64>(),
            contorno,
            caja,
            grosor,
            objetos: Vec::new(),
            marco: None,
        }
    }

    /// Valida los parámetros y prepara la búsqueda (no busca todavía).
    pub fn preparar(&self, p: &ParametrosAcomodo) -> Result<Acomodador, ErrorDqz> {
        if !(p.ancho_cm.is_finite() && p.ancho_cm >= 1.0 && p.ancho_cm <= 10_000.0) {
            return Err(error_parametros("Poné un ancho de rollo válido (en cm).", format!("ancho_cm = {}", p.ancho_cm)));
        }
        if !(p.separacion_cm.is_finite() && (0.0..=10.0).contains(&p.separacion_cm)) {
            return Err(error_parametros(
                "La separación tiene que estar entre 0 y 10 cm.",
                format!("separacion_cm = {}", p.separacion_cm),
            ));
        }
        if !(p.giro_grados.is_finite() && (0.0..=360.0).contains(&p.giro_grados)) {
            return Err(error_parametros("El giro no es válido.", format!("giro_grados = {}", p.giro_grados)));
        }
        if !(p.tiempo_s.is_finite() && p.tiempo_s >= 1.0 && p.tiempo_s <= 3600.0) {
            return Err(error_parametros(
                "El tiempo de búsqueda tiene que estar entre 1 s y 1 hora.",
                format!("tiempo_s = {}", p.tiempo_s),
            ));
        }
        let n = self.det.piezas.len();
        let mut ids: Vec<usize> = match &p.piezas {
            None => (0..n).collect(),
            Some(v) => v.clone(),
        };
        ids.sort_unstable();
        ids.dedup();
        if let Some(&malo) = ids.iter().find(|&&i| i >= n) {
            return Err(error_parametros("Una de las piezas elegidas no existe.", format!("pieza {malo} de {n}")));
        }
        if ids.is_empty() {
            return Err(ErrorDqz::nuevo("nada_elegido", "No hay ninguna pieza tildada para acomodar.", ""));
        }
        let op = Opciones::default();
        let unidades = self.unidades(&ids, p)?;
        let elegidas: Vec<Pieza> = unidades.iter().map(|u| self.pieza_de(u)).collect();
        let (grupos, a_ref) = piezas::agrupar(&elegidas, &op);
        let formas: Vec<_> = grupos.iter().map(|g| piezas::forma_para_acomodar(&elegidas, g, &op)).collect();
        let opa = OpcionesAcomodo {
            ancho: p.ancho_cm * 10.0,
            separacion: p.separacion_cm * 10.0,
            giro: p.giro_grados,
            tiempo: Duration::from_secs_f64(p.tiempo_s),
            semilla: p.semilla,
            corridas: 1,
            progreso: false,
        };
        // ¿Entra cada pieza en el ancho con algún giro permitido? (En sparrow
        // la forma va girada 90° y el ancho es su eje y: el eje x del pliego.)
        let angulos: Vec<f64> = if opa.giro > 0.0 {
            (0..((360.0 / opa.giro).ceil() as usize).max(1)).map(|k| k as f64 * opa.giro).collect()
        } else {
            vec![0.0]
        };
        for (g, forma) in grupos.iter().zip(&formas) {
            let menor = angulos.iter().map(|&a| extension_x(forma, a)).fold(f64::INFINITY, f64::min);
            if menor > opa.ancho + 1e-6 {
                return Err(ErrorDqz::nuevo(
                    "pieza_no_entra",
                    &format!(
                        "La pieza {} no entra en {} cm de ancho, ni girándola.",
                        g.nombre,
                        fmt_cm(p.ancho_cm)
                    ),
                    format!("necesita {:.1} mm, hay {:.1} mm", menor, opa.ancho),
                ));
            }
        }
        let busqueda = Busqueda::nueva(elegidas, grupos, a_ref, &formas, &opa)
            .map_err(|e| ErrorDqz::nuevo("acomodo", "No se pudo preparar el acomodo.", e))?;
        Ok(Acomodador {
            busqueda,
            ids,
            unidades,
            grupo_de: self.resumen.piezas.iter().map(|p| p.grupo).collect(),
            largo_max_mm: p.largo_max_cm.filter(|v| v.is_finite() && *v > 0.0).map(|v| v * 10.0),
            busquedas: 0,
            ultimo: None,
        })
    }
}

/// De las ubicaciones del acomodo (una por unidad) a una por pieza y por
/// descarte: todos los de una unidad comparten la matriz.
fn expandir(unidades: &[Unidad], grupo_de: &[usize], ac: &Acomodo) -> (Vec<UbicacionVista>, Vec<DescarteUbicado>) {
    let mut piezas = Vec::new();
    let mut descartes = Vec::new();
    for u in &ac.ubicaciones {
        let un = &unidades[u.pieza];
        for &id in &un.piezas {
            piezas.push(UbicacionVista { pieza: id, grupo: grupo_de[id], giro: u.giro, matriz: u.matriz });
        }
        for &d in &un.descartes {
            descartes.push(DescarteUbicado { descarte: d, matriz: u.matriz });
        }
    }
    piezas.sort_by_key(|u| u.pieza);
    descartes.sort_by_key(|d| d.descarte);
    (piezas, descartes)
}

fn fmt_cm(v: f64) -> String {
    let s = format!("{v:.1}");
    s.trim_end_matches('0').trim_end_matches('.').replace('.', ",")
}

impl Acomodador {
    fn vista(&self, ac: &Acomodo) -> (Vec<UbicacionVista>, Vec<DescarteUbicado>) {
        expandir(&self.unidades, &self.grupo_de, ac)
    }

    /// Ids de las piezas que se acomodan.
    pub fn piezas(&self) -> &[usize] {
        &self.ids
    }

    /// Último resultado (después de al menos una búsqueda).
    pub fn resultado(&self) -> Option<&ResultadoVista> {
        self.ultimo.as_ref()
    }

    /// Mejor acomodo en el formato del motor (índices de la búsqueda).
    pub fn acomodo(&self) -> Option<&Acomodo> {
        self.busqueda.mejor()
    }

    /// Busca `segundos` (o hasta `cancelar`). La primera vez arranca de cero;
    /// después sigue desde el mejor resultado ("buscar más").
    pub fn buscar(
        &mut self,
        segundos: f64,
        cancelar: &AtomicBool,
        mut avance: impl FnMut(&AvanceVista),
    ) -> Result<ResultadoVista, ErrorDqz> {
        if !(segundos.is_finite() && segundos >= 1.0 && segundos <= 3600.0) {
            return Err(error_parametros(
                "El tiempo de búsqueda tiene que estar entre 1 s y 1 hora.",
                format!("segundos = {segundos}"),
            ));
        }
        let unidades = self.unidades.clone();
        let grupo_de = self.grupo_de.clone();
        let mut avisar = |a: &Avance| {
            let (ubic, desc) = match a.mejora.map(|ac| expandir(&unidades, &grupo_de, ac)) {
                Some((u, d)) => (Some(u), Some(d)),
                None => (None, None),
            };
            avance(&AvanceVista {
                descartes: desc,
                fase: a.fase,
                segundos: a.segundos,
                segundos_total: a.segundos_total,
                largo_mm: a.mejora.map(|m| m.largo),
                aprovechamiento: a.mejora.map(|m| m.aprovechamiento),
                ubicaciones: ubic,
            });
        };
        let r = self.busqueda.buscar(Duration::from_secs_f64(segundos), cancelar, &mut avisar);
        self.busquedas += 1;
        let ac = r
            .map_err(|e| ErrorDqz::nuevo("acomodo", "No se pudo acomodar.", e))?
            .clone();
        let cancelado = cancelar.load(std::sync::atomic::Ordering::Relaxed);

        let piezas = self.busqueda.piezas();
        let contornos: Vec<&[Punto]> = ac.ubicaciones.iter().map(|u| &piezas[u.pieza].contorno[..]).collect();
        let matrices: Vec<Matriz> = ac.ubicaciones.iter().map(|u| u.matriz).collect();
        let v = verificar::verificar(&contornos, &matrices, ac.ancho, ac.separacion, 0.1);
        let supera = self.largo_max_mm.is_some_and(|m| ac.largo > m);
        let mut avisos = Vec::new();
        if let Some(m) = self.largo_max_mm.filter(|_| supera) {
            avisos.push(format!(
                "El pliego mide {} cm de largo y supera el máximo de {} cm.",
                fmt_cm(ac.largo / 10.0),
                fmt_cm(m / 10.0)
            ));
        }
        if !v.ok {
            avisos.push("La verificación del acomodo encontró un problema: revisalo antes de imprimir.".into());
        }
        let (ubicaciones, descartes) = self.vista(&ac);
        let r = ResultadoVista {
            ancho_mm: ac.ancho,
            largo_mm: ac.largo,
            separacion_mm: ac.separacion,
            giro_grados: ac.giro,
            aprovechamiento: ac.aprovechamiento,
            area_piezas_mm2: ac.area_piezas,
            piezas: ubicaciones.len(),
            segundos_busqueda: self.busqueda.segundos(),
            busquedas: self.busquedas,
            cancelado,
            largo_max_mm: self.largo_max_mm,
            supera_largo_max: supera,
            avisos,
            verificacion: VerificacionVista {
                ok: v.ok,
                superposiciones: v.superposiciones.len(),
                separacion_minima_mm: v.separacion_minima,
                dentro_del_ancho: v.ancho_ok,
                sin_espejos: v.rigidas_ok,
            },
            ubicaciones,
            descartes,
        };
        self.ultimo = Some(r.clone());
        Ok(r)
    }
}

// --------------------------------------------------------------- exportar

#[derive(Clone, Debug, Serialize)]
pub struct InformeExportacion {
    pub ruta: String,
    pub bytes: u64,
    pub segundos: f64,
    pub ancho_mm: f64,
    pub largo_mm: f64,
    pub userunit: Option<f64>,
    /// Verificación estructural contra el original (recursos idénticos, sin espejos, etc.).
    pub verificacion_ok: bool,
    pub errores_verificacion: Vec<String>,
    pub avisos: Vec<String>,
}

/// Etapas de [`exportar`]: `preparando`, `armando`, `guardando`, `verificando`.
pub const ETAPAS_EXPORTAR: [&str; 4] = ["preparando", "armando", "guardando", "verificando"];

fn mismo_archivo(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Escribe el PDF acomodado en `destino` y lo verifica contra el original.
/// Se escribe primero en un temporal junto al destino, así un error nunca
/// deja un PDF a medias. Si el destino existe y `sobrescribir` es `false`,
/// devuelve el error `ya_existe`. `etapa(nombre, fracción 0..1)`.
pub fn exportar(
    an: &Analisis,
    ac: &Acomodador,
    destino: &Path,
    userunit: Option<f64>,
    sobrescribir: bool,
    mut etapa: impl FnMut(&str, f64),
) -> Result<InformeExportacion, ErrorDqz> {
    let inicio = Instant::now();
    let acomodo = ac
        .acomodo()
        .ok_or_else(|| ErrorDqz::nuevo("sin_resultado", "Primero acomodá las piezas.", ""))?;
    if destino.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        return Err(ErrorDqz::nuevo(
            "destino_invalido",
            "El archivo de salida tiene que terminar en .pdf.",
            destino.display().to_string(),
        ));
    }
    if mismo_archivo(destino, &an.ruta) {
        return Err(ErrorDqz::nuevo(
            "destino_invalido",
            "No puedo guardar encima del PDF original. Elegí otro nombre.",
            destino.display().to_string(),
        ));
    }
    if destino.exists() && !sobrescribir {
        return Err(ErrorDqz::nuevo("ya_existe", "Ya hay un archivo con ese nombre. ¿Lo reemplazo?", destino.display().to_string()));
    }
    let unidad = userunit.filter(|u| u.is_finite() && *u > 0.0 && *u <= 75_000.0).unwrap_or(1.0);
    let error_exportar = |e: String| ErrorDqz::nuevo("exportar", "No se pudo armar el PDF de salida.", e);

    etapa("preparando", 0.0);
    if let Some(dir) = destino.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| {
            ErrorDqz::nuevo("carpeta", "No pude crear la carpeta de salida.", format!("{}: {e}", dir.display()))
        })?;
    }
    let mut doc = an.doc.clone();
    let (ubic, desc) = ac.vista(acomodo);
    let colocaciones: Vec<Colocacion> = ubic.iter().map(|u| Colocacion { pieza: u.pieza, matriz: u.matriz }).collect();
    let descartes: Vec<Colocacion> = desc.iter().map(|d| Colocacion { pieza: d.descarte, matriz: d.matriz }).collect();

    etapa("armando", 0.1);
    let op = OpcionesSalida { unidad, ..Default::default() };
    let inf = pdf_out::exportar_con_descartes(
        &mut doc,
        &an.pagina,
        &an.det,
        &colocaciones,
        &descartes,
        acomodo.ancho,
        acomodo.largo,
        &op,
    )
    .map_err(error_exportar)?;

    etapa("guardando", 0.4);
    let mut tmp = destino.as_os_str().to_owned();
    tmp.push(".dqz-tmp");
    let tmp = PathBuf::from(tmp);
    pdf_out::guardar(&mut doc, &tmp).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ErrorDqz::nuevo("guardar", "No pude guardar el PDF. ¿Hay lugar en el disco y permiso en esa carpeta?", e)
    })?;
    drop(doc);

    etapa("verificando", 0.7);
    let verif = Document::load(&tmp)
        .map_err(|e| e.to_string())
        .and_then(|s| verificar_salida::verificar_salida(&an.doc, &s));
    if let Err(e) = fs::rename(&tmp, destino) {
        let _ = fs::remove_file(&tmp);
        return Err(ErrorDqz::nuevo(
            "archivo_en_uso",
            "No pude guardar el PDF: puede que esté abierto en otro programa. Cerralo y probá de nuevo.",
            format!("{}: {e}", destino.display()),
        ));
    }
    let (ok, errores) = match verif {
        Ok(v) => (v.ok, v.errores),
        Err(e) => (false, vec![e]),
    };
    let mut avisos = inf.advertencias.clone();
    if !ok {
        avisos.insert(0, "El PDF se guardó, pero la verificación encontró diferencias con el original: revisalo antes de imprimir.".into());
    }
    let bytes = fs::metadata(destino).map(|m| m.len()).unwrap_or(0);
    etapa("listo", 1.0);
    Ok(InformeExportacion {
        ruta: destino.display().to_string(),
        bytes,
        segundos: inicio.elapsed().as_secs_f64(),
        ancho_mm: acomodo.ancho,
        largo_mm: acomodo.largo,
        userunit: (unidad != 1.0).then_some(unidad),
        verificacion_ok: ok,
        errores_verificacion: errores,
        avisos,
    })
}

/// Motor de acomodo y versión (para "Acerca de").
pub fn motor() -> &'static str {
    acomodo::MOTOR
}
