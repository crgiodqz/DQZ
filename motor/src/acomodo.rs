//! Acomodo en el rollo (PLAN.md §5): adaptador a sparrow sobre jagua-rs.
//!
//! El rollo tiene ancho fijo `ancho` (eje X del pliego) y se minimiza el largo
//! (eje Y). En sparrow es al revés (alto fijo, ancho variable), así que al
//! volver se gira 90°: nunca se intercambian ejes, que sería un espejo.
//!
//! jagua-rs agranda cada pieza `sep/2` y achica el rollo `sep/2`, o sea que
//! deja `sep` contra los bordes. Para que las piezas puedan tocar el borde del
//! ancho, el rollo que recibe mide `ancho + 2·sep` y después todo se corre.
//!
//! [`Busqueda`] es la forma de usarlo desde una interfaz: avisa cada mejora
//! con las posiciones actuales (sparrow reporta cada solución factible a un
//! `SolutionListener`), se cancela con una bandera (un `Terminator` propio que
//! sparrow consulta durante la búsqueda) y "buscar más" sigue desde la mejor
//! solución guardada (arranque en caliente de sparrow). La construcción de la
//! solución inicial (1 a 2 s) no se puede interrumpir: la cancelación se
//! atiende apenas termina.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jagua_rs::io::ext_repr::{ExtItem as ItemBase, ExtOrientation, ExtRotation, ExtSPolygon, ExtShape};
use jagua_rs::io::import::Importer;
use jagua_rs::probs::spp::entities::{SPInstance, SPSolution};
use jagua_rs::probs::spp::io::ext_repr::{ExtItem, ExtSPInstance};
use rand::SeedableRng;
use rand::rngs::Xoshiro256PlusPlus;
use serde::{Deserialize, Serialize};
use sparrow::config::DEFAULT_SPARROW_CONFIG;
use sparrow::util::listener::{OptimizationPhase, ReportType, SolutionListener};
use sparrow::util::terminator::Terminator;

use crate::geom::{self, Matriz};
use crate::pdf_in::Punto;
use crate::piezas::{Grupo, Pieza};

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

/// En qué está la búsqueda.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fase {
    /// Armando la primera solución (no se puede interrumpir).
    Construyendo,
    Explorando,
    Comprimiendo,
}

/// Aviso en vivo de [`Busqueda::buscar`].
#[derive(Clone, Debug)]
pub struct Avance<'a> {
    pub fase: Fase,
    /// Segundos desde que empezó esta búsqueda.
    pub segundos: f64,
    /// Segundos pedidos para esta búsqueda.
    pub segundos_total: f64,
    /// La nueva mejor solución, si este aviso es una mejora.
    pub mejora: Option<&'a Acomodo>,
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
    let mut mejor: Option<Acomodo> = None;
    let mut corridas = Vec::new();
    let nunca = AtomicBool::new(false);
    for c in 0..op.corridas.max(1) {
        let semilla = op.semilla.wrapping_add(c as u64);
        let inicio = Instant::now();
        let mut b = Busqueda::nueva(
            piezas.to_vec(),
            grupos.to_vec(),
            a_ref.to_vec(),
            formas,
            &OpcionesAcomodo { semilla, ..op.clone() },
        )?;
        let mut impreso = f64::INFINITY;
        let mut avisar = |a: &Avance| {
            if let Some(m) = a.mejora {
                // Solo mejoras de 5 cm o más, o las de la compresión.
                if op.progreso && (m.largo <= impreso - 50.0 || a.fase == Fase::Comprimiendo) {
                    impreso = m.largo;
                    eprintln!("  corrida {}: {:.0} mm", c + 1, m.largo);
                }
            }
        };
        let a = b.buscar(op.tiempo, &nunca, &mut avisar)?.clone();
        corridas.push(Corrida {
            semilla,
            largo: a.largo,
            segundos: inicio.elapsed().as_secs_f64(),
        });
        if mejor.as_ref().is_none_or(|m| a.largo < m.largo) {
            mejor = Some(a);
        }
    }
    let mut r = mejor.ok_or("no hay piezas para acomodar")?;
    r.corridas = corridas;
    Ok(r)
}

/// Lo fijo de una búsqueda: las piezas, sus grupos y la instancia de sparrow.
struct Contexto {
    piezas: Vec<Pieza>,
    grupos: Vec<Grupo>,
    a_ref: Vec<Matriz>,
    /// Centroide de la referencia de cada grupo (las formas van centradas).
    centros: Vec<Punto>,
    instancia: SPInstance,
    op: OpcionesAcomodo,
    area_piezas: f64,
}

/// Una búsqueda que se puede seguir ("buscar más") y cancelar.
pub struct Busqueda {
    ctx: Contexto,
    /// Mejor solución hasta ahora, en sparrow y en el pliego.
    mejor: Option<(SPSolution, Acomodo)>,
    /// Búsquedas hechas (cada una usa la semilla siguiente).
    vueltas: u64,
    segundos: f64,
}

impl Busqueda {
    pub fn nueva(
        piezas: Vec<Pieza>,
        grupos: Vec<Grupo>,
        a_ref: Vec<Matriz>,
        formas: &[Vec<Punto>],
        op: &OpcionesAcomodo,
    ) -> Result<Self, String> {
        if piezas.is_empty() {
            return Err("no hay piezas para acomodar".into());
        }
        if !(op.ancho > 0.0 && op.ancho.is_finite() && op.separacion >= 0.0 && op.separacion.is_finite()) {
            return Err("ancho o separación inválidos".into());
        }
        if !(0.0..=360.0).contains(&op.giro) {
            return Err("giro inválido".into());
        }
        if formas.len() != grupos.len() || a_ref.len() != piezas.len() {
            return Err("faltan formas o matrices".into());
        }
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
            .enumerate()
            .map(|(k, g)| ExtItem {
                base: ItemBase {
                    id: k as u64,
                    orientation: ExtOrientation {
                        rotation: rotacion.clone(),
                        // Nunca se permite el espejo.
                        reflection_axes: vec![],
                    },
                    shape: ExtShape::SimplePolygon(ExtSPolygon(
                        formas[k]
                            .iter()
                            .map(|p| {
                                // Sparrow usa x = largo, y = ancho: la forma entra
                                // girada +90° para que `al_pliego` la deje derecha.
                                let (x, y) = (p.x - centros[k].x, p.y - centros[k].y);
                                ((-y) as f32, x as f32)
                            })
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
        let config = DEFAULT_SPARROW_CONFIG;
        let importer = Importer::new(
            config.cde_config,
            config.poly_simpl_tolerance,
            config.narrow_concavity_cutoff_ratio,
        );
        let instancia = jagua_rs::probs::spp::io::import_instance(&importer, &instancia_ext)
            .map_err(|e| format!("no se pudo preparar el acomodo: {e:#}"))?;
        let area_piezas = piezas.iter().map(|p| p.area).sum();
        Ok(Busqueda {
            ctx: Contexto { piezas, grupos, a_ref, centros, instancia, op: op.clone(), area_piezas },
            mejor: None,
            vueltas: 0,
            segundos: 0.0,
        })
    }

    /// Mejor acomodo hasta ahora.
    pub fn mejor(&self) -> Option<&Acomodo> {
        self.mejor.as_ref().map(|m| &m.1)
    }

    pub fn piezas(&self) -> &[Pieza] {
        &self.ctx.piezas
    }

    pub fn grupos(&self) -> &[Grupo] {
        &self.ctx.grupos
    }

    pub fn opciones(&self) -> &OpcionesAcomodo {
        &self.ctx.op
    }

    /// Segundos de búsqueda acumulados.
    pub fn segundos(&self) -> f64 {
        self.segundos
    }

    /// Busca durante `tiempo` (o hasta que `cancelar` se ponga en `true`). La
    /// primera vez arranca de cero; las siguientes siguen desde la mejor
    /// solución, que nunca empeora. Devuelve la mejor hasta ahora.
    pub fn buscar(
        &mut self,
        tiempo: Duration,
        cancelar: &AtomicBool,
        avance: &mut dyn FnMut(&Avance),
    ) -> Result<&Acomodo, String> {
        let semilla = self.ctx.op.semilla.wrapping_add(self.vueltas);
        self.vueltas += 1;
        let inicio = Instant::now();
        let mut config = DEFAULT_SPARROW_CONFIG;
        config.rng_seed = Some(semilla as usize);
        config.expl_cfg.time_limit = tiempo.mul_f32(0.8);
        config.cmpr_cfg.time_limit = tiempo.mul_f32(0.2);

        let previo = self.mejor.as_ref().map(|m| m.1.largo).unwrap_or(f64::INFINITY);
        let mut oyente = Oyente {
            ctx: &self.ctx,
            semilla,
            fase: Fase::Construyendo,
            inicio,
            total: tiempo.as_secs_f64(),
            mejor_largo: previo,
            mejor: None,
            error: None,
            avance,
        };
        (oyente.avance)(&Avance {
            fase: Fase::Construyendo,
            segundos: 0.0,
            segundos_total: oyente.total,
            mejora: None,
        });
        let mut corte = Corte { cancelar, limite: None };
        let resultado = sparrow::optimizer::optimize(
            self.ctx.instancia.clone(),
            Xoshiro256PlusPlus::seed_from_u64(semilla),
            &mut oyente,
            &mut corte,
            &config.expl_cfg,
            &config.cmpr_cfg,
            self.mejor.as_ref().map(|m| &m.0),
        );
        let segundos = inicio.elapsed().as_secs_f64();
        let final_ = resultado.map_err(|e| format!("sparrow no pudo acomodar: {e:#}"));
        // La solución final también pasa por el oyente (puede ser la mejor).
        if let Ok(sol) = &final_ {
            oyente.considerar(sol);
        }
        let error = oyente.error.take();
        let nueva = oyente.mejor.take();
        self.segundos += segundos;
        if let Some(m) = nueva {
            self.mejor = Some(m);
        }
        match (&self.mejor, final_) {
            (Some(m), _) => Ok(&m.1),
            (None, Err(e)) => Err(e),
            (None, Ok(_)) => Err(error.unwrap_or_else(|| "el motor no devolvió ningún acomodo".into())),
        }
    }
}

/// Corta la búsqueda por tiempo o cuando se pide cancelar.
struct Corte<'a> {
    cancelar: &'a AtomicBool,
    limite: Option<Instant>,
}

impl Terminator for Corte<'_> {
    fn kill(&self) -> bool {
        self.cancelar.load(Ordering::Relaxed) || self.limite.is_some_and(|t| Instant::now() > t)
    }

    fn new_timeout(&mut self, timeout: Duration) {
        self.limite = Some(Instant::now() + timeout);
    }

    fn timeout_at(&self) -> Option<Instant> {
        self.limite
    }
}

/// Recibe cada solución factible de sparrow, la lleva al pliego y avisa si
/// mejora el largo real.
struct Oyente<'a, 'b> {
    ctx: &'a Contexto,
    semilla: u64,
    fase: Fase,
    inicio: Instant,
    total: f64,
    mejor_largo: f64,
    mejor: Option<(SPSolution, Acomodo)>,
    error: Option<String>,
    avance: &'b mut dyn FnMut(&Avance),
}

impl Oyente<'_, '_> {
    fn considerar(&mut self, sol: &SPSolution) {
        match convertir(self.ctx, sol, self.semilla) {
            Ok(ac) => {
                if ac.largo < self.mejor_largo - 1e-6 {
                    self.mejor_largo = ac.largo;
                    (self.avance)(&Avance {
                        fase: self.fase,
                        segundos: self.inicio.elapsed().as_secs_f64(),
                        segundos_total: self.total,
                        mejora: Some(&ac),
                    });
                    self.mejor = Some((sol.clone(), ac));
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
}

impl SolutionListener for Oyente<'_, '_> {
    fn report(&mut self, tipo: ReportType, sol: &SPSolution) {
        if matches!(tipo, ReportType::ExplFeas | ReportType::CmprFeas) {
            self.considerar(sol);
        }
    }

    fn report_phase(&mut self, fase: OptimizationPhase) {
        self.fase = match fase {
            OptimizationPhase::Exploration => Fase::Explorando,
            OptimizationPhase::Compression => Fase::Comprimiendo,
        };
        (self.avance)(&Avance {
            fase: self.fase,
            segundos: self.inicio.elapsed().as_secs_f64(),
            segundos_total: self.total,
            mejora: None,
        });
    }
}

/// Lleva una solución de sparrow al pliego, con el largo medido sobre los
/// contornos reales.
fn convertir(ctx: &Contexto, sol: &SPSolution, semilla: u64) -> Result<Acomodo, String> {
    let op = &ctx.op;
    let s = op.separacion;
    let ext = jagua_rs::probs::spp::io::export(sol, *sparrow::EPOCH);
    let largo_tira = f64::from(ext.strip_width);

    // Del rollo de sparrow (x a lo largo, y a lo ancho) al pliego (x a lo
    // ancho, y a lo largo): giro de -90° y corrimiento de `sep`.
    let al_pliego: Matriz = [0.0, -1.0, 1.0, 0.0, -s, largo_tira - s];

    let mut libres: Vec<Vec<usize>> = ctx.grupos.iter().map(|g| g.miembros.clone()).collect();
    for l in &mut libres {
        l.reverse();
    }
    let mut ubicaciones = Vec::with_capacity(ctx.piezas.len());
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
        let c = ctx.centros[g];
        let m = geom::luego(
            geom::luego(
                geom::luego(
                    geom::luego(ctx.a_ref[pieza], geom::traslacion(-c.x, -c.y)),
                    geom::giro(90.0),
                ),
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
        for p in &ctx.piezas[u.pieza].contorno {
            let q = geom::aplicar(&u.matriz, *p);
            ymin = ymin.min(q.y);
            ymax = ymax.max(q.y);
        }
    }
    for u in &mut ubicaciones {
        u.matriz = geom::luego(u.matriz, geom::traslacion(0.0, -ymin));
    }
    let largo = ymax - ymin;
    Ok(Acomodo {
        motor: MOTOR.into(),
        ancho: op.ancho,
        separacion: s,
        giro: op.giro,
        largo,
        aprovechamiento: ctx.area_piezas / (op.ancho * largo),
        area_piezas: ctx.area_piezas,
        semilla,
        tiempo_por_corrida_s: op.tiempo.as_secs_f64(),
        corridas: Vec::new(),
        ubicaciones,
    })
}
