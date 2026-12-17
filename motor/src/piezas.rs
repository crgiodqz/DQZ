//! Detección de piezas de moldería (PLAN.md §3, pasos 2 a 8).
//!
//! Recibe los objetos pintados de [`crate::pdf_in`] y devuelve los contornos
//! de las piezas, los marcos del pliego y lo que se descartó con su motivo.
//! [`agrupar`] junta las piezas iguales (solo por giro, nunca por espejo) y
//! [`forma_para_acomodar`] da el polígono simplificado que nunca queda más
//! chico que la pieza real.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::geom::{self, Matriz};
use crate::pdf_in::{Caja, Objeto, Pagina, Punto, Tipo};

#[derive(Clone, Debug)]
pub struct Opciones {
    /// Área mínima de un candidato, en mm² (50 cm²).
    pub area_min: f64,
    /// Área máxima de una pieza, en mm² (3 m²). Los marcos no tienen tope.
    pub area_max: f64,
    /// Dos contornos a menos de esta distancia de Hausdorff (mm) son el mismo
    /// (relleno, trazo y recorte de una misma pieza, que Corel a veces exporta
    /// con 2 o 3 mm de diferencia).
    pub tol_duplicado: f64,
    /// Diferencia de área relativa máxima entre duplicados.
    pub area_duplicado: f64,
    /// Tolerancia de contención (mm): un vértice a menos de esto del borde
    /// cuenta como adentro.
    pub tol_contencion: f64,
    /// Douglas-Peucker para la forma de acomodo, en mm.
    pub tol_simplificar: f64,
    /// Dos piezas son del mismo tipo si, giradas un múltiplo de 90°, sus
    /// bordes quedan a menos de esto (mm).
    pub tol_grupo: f64,
}

impl Default for Opciones {
    fn default() -> Self {
        Opciones {
            area_min: 5_000.0,
            area_max: 3_000_000.0,
            tol_duplicado: 4.0,
            area_duplicado: 0.03,
            tol_contencion: 1.0,
            tol_simplificar: 0.5,
            tol_grupo: 1.0,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Pieza {
    pub id: usize,
    /// Contorno real en mm de página, antihorario: la unión de las copias
    /// (relleno, trazo, recorte) del mismo contorno.
    pub contorno: Vec<Punto>,
    pub area: f64,
    pub caja: Caja,
    /// Grosor de trazo máximo entre las copias, en mm (0 si no se traza).
    pub grosor: f64,
    /// Objetos de la página que dibujan este contorno.
    pub objetos: Vec<usize>,
    /// Índice en [`Deteccion::marcos`] del marco que la contiene.
    pub marco: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Marco {
    pub objetos: Vec<usize>,
    pub caja: Caja,
    /// Candidatos que contiene directamente.
    pub contiene: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Motivo {
    /// Rectángulo que contiene 2 o más contornos: es el pliego.
    Marco,
    /// Más grande que el área máxima de una pieza.
    MuyGrande,
    /// Recorte sin trazo ni relleno que solo encierra imágenes o nada.
    RecorteDeImagen,
    /// Recorte relleno de muchas rebanadas chicas (degradé hecho a mano).
    Rebanadas,
    /// Relleno de sombreado sin trazo.
    Sombreado,
    /// Contenido dentro de otra pieza (parte del diseño).
    Contenido,
}

#[derive(Clone, Debug, Serialize)]
pub struct Descarte {
    pub objetos: Vec<usize>,
    /// Contorno (mm de página), para mostrarlo en gris.
    pub contorno: Vec<Punto>,
    pub caja: Caja,
    pub area: f64,
    pub motivo: Motivo,
    /// No es seguro que no sea pieza: se muestra resaltado.
    pub dudoso: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Deteccion {
    pub piezas: Vec<Pieza>,
    pub marcos: Vec<Marco>,
    pub descartes: Vec<Descarte>,
}

impl Deteccion {
    pub fn dudosos(&self) -> impl Iterator<Item = &Descarte> {
        self.descartes.iter().filter(|d| d.dudoso)
    }
}

/// Un contorno cerrado de un objeto.
struct Candidato {
    objeto: usize,
    contorno: Vec<Punto>,
    area: f64,
    caja: Caja,
}

/// Copias del mismo contorno.
struct Grupo0 {
    miembros: Vec<usize>,
    contorno: Vec<Punto>,
    area: f64,
    caja: Caja,
    pintado: bool,
    trazado: bool,
    grosor: f64,
    rectangulo: bool,
}

pub fn detectar(pagina: &Pagina, op: &Opciones) -> Deteccion {
    let objetos = &pagina.objetos;
    let cands = candidatos(objetos, op);
    let grupos = deduplicar(objetos, &cands, op);
    let n = grupos.len();

    // Contención entre contornos: dentro[i] = contornos dentro de i.
    let mut dentro: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        for j in 0..n {
            if i != j
                && grupos[j].area < grupos[i].area
                && geom::caja_dentro(&grupos[j].caja, &grupos[i].caja, op.tol_contencion)
                && geom::contenido(&grupos[j].contorno, &grupos[i].contorno, op.tol_contencion)
            {
                dentro[i].push(j);
            }
        }
    }

    let mut det = Deteccion::default();
    let mut vivo = vec![true; n];
    let descartar = |det: &mut Deteccion, g: &Grupo0, motivo, dudoso| {
        det.descartes.push(Descarte {
            objetos: g.miembros.iter().map(|&c| cands[c].objeto).collect(),
            contorno: g.contorno.clone(),
            caja: g.caja,
            area: g.area,
            motivo,
            dudoso,
        });
    };

    // Marcos (antes que los exteriores): rectángulo con 2 o más contornos
    // pintados que contiene directamente.
    let mut indice_marco: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if !grupos[i].rectangulo {
            continue;
        }
        let directos = dentro[i]
            .iter()
            .filter(|&&j| !dentro[i].iter().any(|&k| k != j && dentro[k].contains(&j)))
            .filter(|&&j| grupos[j].pintado)
            .count();
        if directos >= 2 {
            vivo[i] = false;
            indice_marco[i] = Some(det.marcos.len());
            det.marcos.push(Marco {
                objetos: grupos[i].miembros.iter().map(|&c| cands[c].objeto).collect(),
                caja: grupos[i].caja,
                contiene: directos,
            });
            descartar(&mut det, &grupos[i], Motivo::Marco, false);
        }
    }

    // Qué objetos recorta cada contorno (siguiendo la cadena de recortes).
    let mut grupo_de_clip: HashMap<usize, usize> = HashMap::new();
    for (g, grupo) in grupos.iter().enumerate() {
        for &c in &grupo.miembros {
            if matches!(objetos[cands[c].objeto].tipo, Tipo::Clip { .. }) {
                grupo_de_clip.insert(cands[c].objeto, g);
            }
        }
    }
    let mut recortados: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (o, obj) in objetos.iter().enumerate() {
        let mut clip = obj.clip;
        let mut vistos = 0;
        while let Some(c) = clip {
            if let Some(&g) = grupo_de_clip.get(&c) {
                if !grupos[g].miembros.iter().any(|&m| cands[m].objeto == o)
                    && recortados[g].last() != Some(&o)
                {
                    recortados[g].push(o);
                }
            }
            vistos += 1;
            if vistos > 256 {
                break;
            }
            clip = objetos[c].clip;
        }
    }

    for g in 0..n {
        if !vivo[g] {
            continue;
        }
        let grupo = &grupos[g];
        let dentro_clip = &recortados[g];
        let motivo = if grupo.area > op.area_max {
            Some((Motivo::MuyGrande, false))
        } else if !grupo.pintado
            && !dentro_clip
                .iter()
                .any(|&o| matches!(objetos[o].tipo, Tipo::Trazado { .. }))
        {
            // Un recorte que no es rectángulo podría ser una pieza sin trazo
            // con una foto: se avisa.
            Some((Motivo::RecorteDeImagen, !grupo.rectangulo))
        } else if es_rebanado(objetos, dentro_clip, grupo.area, op) {
            Some((Motivo::Rebanadas, false))
        } else if !grupo.trazado
            && dentro_clip
                .iter()
                .any(|&o| matches!(objetos[o].tipo, Tipo::Sombreado))
        {
            Some((Motivo::Sombreado, true))
        } else {
            None
        };
        if let Some((motivo, dudoso)) = motivo {
            vivo[g] = false;
            descartar(&mut det, grupo, motivo, dudoso);
        }
    }

    // Exteriores: lo que está dentro de otro contorno vivo es diseño.
    let interior: Vec<bool> = (0..n)
        .map(|j| vivo[j] && (0..n).any(|i| vivo[i] && dentro[i].contains(&j)))
        .collect();
    for g in 0..n {
        if interior[g] {
            vivo[g] = false;
            descartar(&mut det, &grupos[g], Motivo::Contenido, false);
        }
    }

    for (g, grupo) in grupos.into_iter().enumerate() {
        if !vivo[g] {
            continue;
        }
        let marco = (0..n)
            .filter(|&i| dentro[i].contains(&g))
            .find_map(|i| indice_marco[i]);
        det.piezas.push(Pieza {
            id: det.piezas.len(),
            contorno: grupo.contorno,
            area: grupo.area,
            caja: grupo.caja,
            grosor: grupo.grosor,
            objetos: grupo.miembros.iter().map(|&c| cands[c].objeto).collect(),
            marco,
        });
    }
    det
}

fn candidatos(objetos: &[Objeto], op: &Opciones) -> Vec<Candidato> {
    let mut r = Vec::new();
    for (i, o) in objetos.iter().enumerate() {
        let cierra_siempre = match o.tipo {
            Tipo::Clip { .. } => true,
            Tipo::Trazado { .. } => o.tipo.rellena().is_some(),
            _ => continue,
        };
        for s in &o.subtrazados {
            if s.puntos.len() < 3 || !(cierra_siempre || s.cerrado) {
                continue;
            }
            let area = geom::area(&s.puntos);
            if area < op.area_min {
                continue;
            }
            let contorno = geom::antihorario(s.puntos.clone());
            r.push(Candidato {
                objeto: i,
                caja: geom::caja(&contorno),
                contorno,
                area,
            });
        }
    }
    r
}

fn deduplicar(objetos: &[Objeto], cands: &[Candidato], op: &Opciones) -> Vec<Grupo0> {
    let n = cands.len();
    let mut padre: Vec<usize> = (0..n).collect();
    fn raiz(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let parecidas = |a: &Candidato, b: &Candidato| {
        let t = op.tol_duplicado;
        (a.caja.xmin - b.caja.xmin).abs() <= t
            && (a.caja.ymin - b.caja.ymin).abs() <= t
            && (a.caja.xmax - b.caja.xmax).abs() <= t
            && (a.caja.ymax - b.caja.ymax).abs() <= t
            && (a.area - b.area).abs() <= op.area_duplicado * a.area.max(b.area)
    };
    let mut orden: Vec<usize> = (0..n).collect();
    orden.sort_by(|&a, &b| cands[a].caja.xmin.total_cmp(&cands[b].caja.xmin));
    for (k, &i) in orden.iter().enumerate() {
        for &j in &orden[k + 1..] {
            if cands[j].caja.xmin - cands[i].caja.xmin > op.tol_duplicado {
                break;
            }
            if !parecidas(&cands[i], &cands[j]) || raiz(&mut padre, i) == raiz(&mut padre, j) {
                continue;
            }
            if geom::hausdorff_rapida(&cands[i].contorno, &cands[j].contorno, op.tol_duplicado)
                <= op.tol_duplicado
            {
                let (ri, rj) = (raiz(&mut padre, i), raiz(&mut padre, j));
                padre[ri] = rj;
            }
        }
    }
    let mut por_raiz: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = raiz(&mut padre, i);
        por_raiz.entry(r).or_default().push(i);
    }
    let mut grupos: Vec<Grupo0> = por_raiz
        .into_values()
        .map(|miembros| {
            let polis: Vec<&[Punto]> = miembros.iter().map(|&c| &cands[c].contorno[..]).collect();
            let contorno = if polis.len() == 1 {
                polis[0].to_vec()
            } else {
                geom::unir(&polis).unwrap_or_else(|| {
                    // Si la unión falla, la copia más grande.
                    let mayor = miembros
                        .iter()
                        .max_by(|&&a, &&b| cands[a].area.total_cmp(&cands[b].area))
                        .copied()
                        .unwrap_or(miembros[0]);
                    cands[mayor].contorno.clone()
                })
            };
            let tipos: Vec<&Tipo> = miembros.iter().map(|&c| &objetos[cands[c].objeto].tipo).collect();
            let pintado = tipos.iter().any(|t| matches!(t, Tipo::Trazado { .. }));
            let trazado = tipos.iter().any(|t| t.traza());
            let grosor = miembros
                .iter()
                .map(|&c| &objetos[cands[c].objeto])
                .filter(|o| o.tipo.traza())
                .map(|o| o.grosor)
                .fold(0.0, f64::max);
            let caja = geom::caja(&contorno);
            let area = geom::area(&contorno);
            let rectangulo = es_rectangulo(&contorno, &caja, area);
            let mut miembros = miembros;
            miembros.sort_unstable();
            Grupo0 { miembros, contorno, area, caja, pintado, trazado, grosor, rectangulo }
        })
        .collect();
    // Orden estable: de abajo hacia arriba y de izquierda a derecha.
    grupos.sort_by(|a, b| {
        (a.caja.ymin.round(), a.caja.xmin.round())
            .partial_cmp(&(b.caja.ymin.round(), b.caja.xmin.round()))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.miembros[0].cmp(&b.miembros[0]))
    });
    grupos
}

fn es_rectangulo(contorno: &[Punto], caja: &Caja, area: f64) -> bool {
    area >= 0.98 * caja.ancho() * caja.alto() || geom::simplificar(contorno, 0.05).len() == 4
}

/// Un recorte relleno de 8 o más rebanadas chicas que cubren casi todo.
fn es_rebanado(objetos: &[Objeto], recortados: &[usize], area: f64, op: &Opciones) -> bool {
    let rebanadas: Vec<f64> = recortados
        .iter()
        .map(|&o| &objetos[o])
        .filter(|o| o.tipo.rellena().is_some())
        .map(|o| o.subtrazados.iter().map(|s| geom::area(&s.puntos)).sum::<f64>())
        .filter(|&a| a < op.area_min)
        .collect();
    rebanadas.len() >= 8 && rebanadas.iter().sum::<f64>() >= 0.8 * area
}

/// Tipo de pieza: piezas que coinciden girando un múltiplo de 90°.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grupo {
    pub id: usize,
    /// Por ejemplo "56×80" (cm de la caja de la referencia).
    pub nombre: String,
    /// Índice (en el arreglo de piezas recibido) de la pieza de referencia.
    pub referencia: usize,
    pub miembros: Vec<usize>,
    /// Distancia de Hausdorff máxima de un miembro a la referencia, en mm.
    pub desvio: f64,
}

/// Agrupa piezas iguales. Devuelve los grupos y, por pieza, la matriz rígida
/// (giro de k·90° más traslación, determinante +1) que la lleva sobre la
/// referencia de su grupo. Nunca se compara contra el espejo.
pub fn agrupar(piezas: &[Pieza], op: &Opciones) -> (Vec<Grupo>, Vec<Matriz>) {
    let mut grupos: Vec<Grupo> = Vec::new();
    let mut a_ref = vec![geom::IDENTIDAD; piezas.len()];
    let centros: Vec<Punto> = piezas.iter().map(|p| geom::centroide(&p.contorno)).collect();
    for (i, p) in piezas.iter().enumerate() {
        let mut mejor: Option<(usize, Matriz, f64)> = None;
        for (g, grupo) in grupos.iter().enumerate() {
            let r = &piezas[grupo.referencia];
            if (r.area - p.area).abs() > 0.01 * r.area {
                continue;
            }
            for k in 0..4 {
                let m = geom::luego(
                    geom::luego(
                        geom::traslacion(-centros[i].x, -centros[i].y),
                        geom::giro(90.0 * k as f64),
                    ),
                    geom::traslacion(centros[grupo.referencia].x, centros[grupo.referencia].y),
                );
                let movido = geom::transformar(&m, &p.contorno);
                let c = geom::caja(&movido);
                let t = 2.0 * op.tol_grupo;
                if (c.ancho() - r.caja.ancho()).abs() > t || (c.alto() - r.caja.alto()).abs() > t {
                    continue;
                }
                let d = geom::hausdorff_rapida(&movido, &r.contorno, op.tol_grupo);
                if d <= op.tol_grupo && mejor.as_ref().is_none_or(|b| d < b.2) {
                    mejor = Some((g, m, d));
                }
            }
        }
        match mejor {
            Some((g, m, d)) => {
                grupos[g].miembros.push(i);
                grupos[g].desvio = grupos[g].desvio.max(d);
                a_ref[i] = m;
            }
            None => grupos.push(Grupo {
                id: grupos.len(),
                nombre: format!(
                    "{:.0}×{:.0}",
                    p.caja.ancho() / 10.0,
                    p.caja.alto() / 10.0
                ),
                referencia: i,
                miembros: vec![i],
                desvio: 0.0,
            }),
        }
    }
    (grupos, a_ref)
}

/// Polígono para acomodar un grupo, en coordenadas de la referencia:
/// Douglas-Peucker a `tol_simplificar` y después agrandado
/// `tol_simplificar + desvío del grupo + medio trazo + 0,05 mm` (este último
/// cubre las cuerdas de los arcos). Así contiene a cada miembro del grupo.
pub fn forma_para_acomodar(piezas: &[Pieza], grupo: &Grupo, op: &Opciones) -> Vec<Punto> {
    let r = &piezas[grupo.referencia];
    let grosor = grupo
        .miembros
        .iter()
        .map(|&m| piezas[m].grosor)
        .fold(0.0, f64::max);
    let simple = geom::simplificar(&r.contorno, op.tol_simplificar);
    let margen = op.tol_simplificar + grupo.desvio + grosor / 2.0 + 0.05;
    geom::agrandar(&simple, margen).unwrap_or_else(|| {
        // Sin unión redonda: la caja agrandada siempre contiene.
        let c = r.caja;
        let m = margen + op.tol_simplificar;
        vec![
            Punto { x: c.xmin - m, y: c.ymin - m },
            Punto { x: c.xmax + m, y: c.ymin - m },
            Punto { x: c.xmax + m, y: c.ymax + m },
            Punto { x: c.xmin - m, y: c.ymax + m },
        ]
    })
}

/// Piezas que hay que acomodar juntas porque una está encima de otra.
///
/// Lo que está entero adentro de otra pieza ya es parte de su diseño (se
/// descarta como [`Motivo::Contenido`] y sale con ella). Lo que hoy queda
/// suelto es lo que se sale un poco del borde: un logo o un nombre que
/// asoma, o dos partes de un mismo dibujo que se pisan. Una pieza se junta
/// con otra más grande si al menos la mitad de su área cae adentro de ella.
/// Los marcos del pliego no son piezas, así que nunca hacen de contenedor.
/// Devuelve los grupos de 2 o más (índices de `piezas`), ordenados.
pub fn juntar_encimadas(piezas: &[Pieza]) -> Vec<Vec<usize>> {
    let n = piezas.len();
    let mut padre: Vec<usize> = (0..n).collect();
    fn raiz(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for a in 0..n {
        for b in 0..n {
            let (pa, pb) = (&piezas[a], &piezas[b]);
            if a == b || pb.area > pa.area || (pb.area == pa.area && b < a) {
                continue;
            }
            if pa.caja.interseccion(&pb.caja).is_none() {
                continue;
            }
            if geom::area_interseccion(&pb.contorno, &pa.contorno) >= 0.5 * pb.area {
                let (ra, rb) = (raiz(&mut padre, a), raiz(&mut padre, b));
                padre[rb] = ra;
            }
        }
    }
    let mut por_raiz: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = raiz(&mut padre, i);
        por_raiz.entry(r).or_default().push(i);
    }
    let mut r: Vec<Vec<usize>> = por_raiz.into_values().filter(|g| g.len() >= 2).collect();
    for g in &mut r {
        g.sort_unstable();
    }
    r.sort();
    r
}

/// Índice del marco que contiene más piezas.
pub fn marco_principal(det: &Deteccion) -> Option<usize> {
    (0..det.marcos.len()).max_by_key(|&m| det.piezas.iter().filter(|p| p.marco == Some(m)).count())
}
