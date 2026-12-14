//! Acomodo en el rollo (PLAN.md §5): adaptador a sparrow sobre jagua-rs.
//!
//! El rollo tiene ancho fijo `ancho` (eje X del pliego) y se minimiza el largo
//! (eje Y). En sparrow es al revés (alto fijo, ancho variable), así que al
//! volver se gira 90°: nunca se intercambian ejes, que sería un espejo.
//!
//! jagua-rs agranda cada pieza `sep/2` y achica el rollo `sep/2`, o sea que
//! deja `sep` contra los bordes. Para que las piezas puedan tocar el borde del
//! ancho, el rollo que recibe mide `ancho + 2·sep` y después todo se corre.

use std::time::{Duration, Instant};

use jagua_rs::io::ext_repr::{ExtItem as ItemBase, ExtOrientation, ExtRotation, ExtSPolygon, ExtShape};
use jagua_rs::io::import::Importer;
use jagua_rs::probs::spp::io::ext_repr::{ExtItem, ExtSPInstance};
use jagua_rs::probs::spp::entities::SPSolution;
use rand::SeedableRng;
use rand::rngs::Xoshiro256PlusPlus;
use serde::{Deserialize, Serialize};
use sparrow::config::DEFAULT_SPARROW_CONFIG;
use sparrow::util::listener::{ReportType, SolutionListener};
use sparrow::util::terminator::BasicTerminator;

use crate::geom::{self, Matriz};
use crate::piezas::{Grupo, Pieza};
use crate::pdf_in::Punto;

/// Motor y versión exactos (dependencia git fijada en `motor/Cargo.toml`).
pub const MOTOR: &str = "sparrow 0.3.0 (git 6186a79, MIT) + jagua-rs 2.0.0 (MPL-2.0)";

#[derive(Clone, Debug)]
pub struct OpcionesAcomodo {
    /// Ancho del rollo en mm.
    pub ancho: f64,
    /// Separación mínima entre piezas en mm.
    pub separacion: f64,
    /// Paso de giro en grados (90 → 0, 90, 180, 270). 0 = sin girar.
    pub giro: f64,
    /// Tiempo de búsqueda por corrida.
    pub tiempo: Duration,
    pub semilla: u64,
    /// Corridas con semillas `semilla`, `semilla+1`, ...; gana la más corta.
    pub corridas: usize,
    /// Mostrar el largo en vivo por la salida de error.
    pub progreso: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ubicacion {
    /// Índice de la pieza en el arreglo recibido.
    pub pieza: usize,
    pub grupo: usize,
    /// Giro en grados.
    pub giro: f64,
    /// Matriz rígida (determinante +1) de mm de página a mm del pliego.
    pub matriz: Matriz,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Corrida {
    pub semilla: u64,
    pub largo: f64,
    pub segundos: f64,
}

/// Resultado. El pliego va de `x = 0` a `ancho` y de `y = 0` a `largo`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Acomodo {
    pub motor: String,
    pub ancho: f64,
    pub separacion: f64,
    pub giro: f64,
    /// Largo usado en mm, medido sobre los contornos reales.
    pub largo: f64,
    /// Área de las piezas sobre `ancho × largo`.
    pub aprovechamiento: f64,
    pub area_piezas: f64,
    /// Semilla de la corrida ganadora.
    pub semilla: u64,
    pub tiempo_por_corrida_s: f64,
    pub corridas: Vec<Corrida>,
    pub ubicaciones: Vec<Ubicacion>,
}

/// Imprime el largo de cada solución válida que encuentra sparrow.
struct Progreso {
    activo: bool,
    corrida: usize,
    sep: f64,
    mejor: f64,
}

impl SolutionListener for Progreso {
    fn report(&mut self, tipo: ReportType, sol: &SPSolution) {
        if !self.activo || !matches!(tipo, ReportType::ExplFeas | ReportType::CmprFeas) {
            return;
        }
        let largo = f64::from(sol.strip_width()) - 2.0 * self.sep;
        // Solo mejoras de 5 cm o más, o la final de la compresión.
        if largo <= self.mejor - 50.0 || (tipo == ReportType::CmprFeas && largo < self.mejor) {
            self.mejor = largo;
            eprintln!("  corrida {}: {:.0} mm", self.corrida + 1, largo);
        }
    }
}

/// Acomoda las piezas. `a_ref[i]` lleva la pieza `i` sobre la referencia de
/// su grupo y `formas[g]` es el polígono de acomodo del grupo `g` (en
/// coordenadas de la referencia, ver [`crate::piezas::forma_para_acomodar`]).
pub fn acomodar(
    piezas: &[Pieza],
    grupos: &[Grupo],
    a_ref: &[Matriz],
    formas: &[Vec<Punto>],
    op: &OpcionesAcomodo,
) -> Result<Acomodo, String> {
    if piezas.is_empty() {
        return Err("no hay piezas para acomodar".into());
    }
    if !(op.ancho > 0.0 && op.separacion >= 0.0) {
        return Err("ancho o separación inválidos".into());
    }
    let mut mejor: Option<Acomodo> = None;
    let mut corridas = Vec::new();
    for c in 0..op.corridas.max(1) {
        let semilla = op.semilla.wrapping_add(c as u64);
        let inicio = Instant::now();
        let a = una_corrida(piezas, grupos, a_ref, formas, op, semilla, c)?;
        corridas.push(Corrida {
            semilla,
            largo: a.largo,
            segundos: inicio.elapsed().as_secs_f64(),
        });
        if mejor.as_ref().is_none_or(|m| a.largo < m.largo) {
            mejor = Some(a);
        }
    }
    let mut r = mejor.expect("al menos una corrida");
    r.corridas = corridas;
    Ok(r)
}

fn una_corrida(
    piezas: &[Pieza],
    grupos: &[Grupo],
    a_ref: &[Matriz],
    formas: &[Vec<Punto>],
    op: &OpcionesAcomodo,
    semilla: u64,
    corrida: usize,
) -> Result<Acomodo, String> {
    let s = op.separacion;
    let rotacion = if op.giro > 0.0 {
        ExtRotation::Stepped { step: op.giro as f32 }
    } else {
        ExtRotation::Discrete { angles: vec![0.0] }
    };

    // Formas centradas en el centroide de la referencia (precisión de f32).
    let centros: Vec<Punto> = grupos
        .iter()
        .map(|g| geom::centroide(&piezas[g.referencia].contorno))
        .collect();
    let items = grupos
        .iter()
        .map(|g| ExtItem {
            base: ItemBase {
                id: g.id as u64,
                orientation: ExtOrientation {
                    rotation: rotacion.clone(),
                    // Nunca se permite el espejo.
                    reflection_axes: vec![],
                },
                shape: ExtShape::SimplePolygon(ExtSPolygon(
                    formas[g.id]
                        .iter()
                        .map(|p| ((p.x - centros[g.id].x) as f32, (p.y - centros[g.id].y) as f32))
                        .collect(),
                )),
                min_quality: None,
            },
            demand: g.miembros.len() as u64,
        })
        .collect();
    let instancia_ext = ExtSPInstance {
        name: "dqz".into(),
        min_item_separation: s as f32,
        items,
        strip_height: (op.ancho + 2.0 * s) as f32,
    };

    let mut config = DEFAULT_SPARROW_CONFIG;
    config.rng_seed = Some(semilla as usize);
    config.expl_cfg.time_limit = op.tiempo.mul_f32(0.8);
    config.cmpr_cfg.time_limit = op.tiempo.mul_f32(0.2);
    let importer = Importer::new(
        config.cde_config,
        config.poly_simpl_tolerance,
        config.narrow_concavity_cutoff_ratio,
    );
    let instancia = jagua_rs::probs::spp::io::import_instance(&importer, &instancia_ext)
        .map_err(|e| format!("no se pudo preparar el acomodo: {e:#}"))?;
    let mut progreso = Progreso {
        activo: op.progreso,
        corrida,
        sep: s,
        mejor: f64::INFINITY,
    };
    let solucion = sparrow::optimizer::optimize(
        instancia,
        Xoshiro256PlusPlus::seed_from_u64(semilla),
        &mut progreso,
        &mut BasicTerminator::new(),
        &config.expl_cfg,
        &config.cmpr_cfg,
        None,
    )
    .map_err(|e| format!("sparrow no pudo acomodar: {e:#}"))?;
    let ext = jagua_rs::probs::spp::io::export(&solucion, *sparrow::EPOCH);
    let largo_tira = f64::from(ext.strip_width);

    // Del rollo de sparrow (x a lo largo, y a lo ancho) al pliego (x a lo
    // ancho, y a lo largo): giro de -90° y corrimiento de `sep`.
    let al_pliego: Matriz = [0.0, -1.0, 1.0, 0.0, -s, largo_tira - s];

    let mut libres: Vec<Vec<usize>> = grupos.iter().map(|g| g.miembros.clone()).collect();
    for l in &mut libres {
        l.reverse();
    }
    let mut ubicaciones = Vec::with_capacity(piezas.len());
    for colocada in &ext.layout.placed_items {
        let g = colocada.item_id as usize;
        let t = &colocada.transformation;
        if t.reflected {
            return Err("el motor devolvió una pieza espejada".into());
        }
        let giro = f64::from(t.rotation).rem_euclid(360.0);
        if op.giro > 0.0 {
            let k = giro / op.giro;
            if (k - k.round()).abs() * op.giro > 1e-3 && (360.0 - giro) > 1e-3 {
                return Err(format!("giro no permitido: {giro}°"));
            }
        }
        let pieza = libres
            .get_mut(g)
            .and_then(Vec::pop)
            .ok_or("el motor ubicó más piezas que las pedidas")?;
        let m = geom::luego(
            geom::luego(
                geom::luego(a_ref[pieza], geom::traslacion(-centros[g].x, -centros[g].y)),
                geom::luego(
                    geom::giro(f64::from(t.rotation)),
                    geom::traslacion(f64::from(t.translation.0), f64::from(t.translation.1)),
                ),
            ),
            al_pliego,
        );
        ubicaciones.push(Ubicacion {
            pieza,
            grupo: g,
            giro: geom::angulo(&m),
            matriz: m,
        });
    }
    if libres.iter().any(|l| !l.is_empty()) {
        return Err("el motor no ubicó todas las piezas".into());
    }
    ubicaciones.sort_by_key(|u| u.pieza);

    // Largo sobre los contornos reales; se baja todo para empezar en y = 0.
    let (mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY);
    for u in &ubicaciones {
        for p in &piezas[u.pieza].contorno {
            let q = geom::aplicar(&u.matriz, *p);
            ymin = ymin.min(q.y);
            ymax = ymax.max(q.y);
        }
    }
    for u in &mut ubicaciones {
        u.matriz = geom::luego(u.matriz, geom::traslacion(0.0, -ymin));
    }
    let largo = ymax - ymin;
    let area_piezas: f64 = piezas.iter().map(|p| p.area).sum();
    Ok(Acomodo {
        motor: MOTOR.into(),
        ancho: op.ancho,
        separacion: s,
        giro: op.giro,
        largo,
        aprovechamiento: area_piezas / (op.ancho * largo),
        area_piezas,
        semilla,
        tiempo_por_corrida_s: op.tiempo.as_secs_f64(),
        corridas: Vec::new(),
        ubicaciones,
    })
}
