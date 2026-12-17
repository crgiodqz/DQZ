//! Escritura del PDF de salida (PLAN.md §4, opción B con poda por pieza).
//!
//! Cada pieza ubicada es un Form XObject propio con las operaciones del
//! contenido original que le pertenecen, copiadas byte a byte (las
//! operaciones de estado se conservan siempre). Los Forms comparten un único
//! diccionario de recursos: el de la página original, con solo los nombres
//! que se usan; sus valores son los mismos objetos (imágenes, SMask,
//! ExtGState, ICC, fuentes, propiedades /OC), que `lopdf` vuelve a escribir
//! sin recomprimir. La página nueva lleva el mismo `/Group` de transparencia
//! y el catálogo conserva `/OCProperties` y `/OutputIntents`.
//!
//! La página dibuja cada pieza con
//! `q <giro+traslación> cm <contorno agrandado ½ trazo> W n /DQZk Do Q`.
//! El recorte está en coordenadas del original (las del Form), así que el
//! mismo contorno sirve para la comparación visual (ver
//! [`crate::verificar_salida::leer_salida`]).
//!
//! Poda: el contenido se arma como un árbol de bloques `q … Q` y hojas
//! (trazado + pintura, `BT … ET`, `Do`, `sh`, imagen en línea). Cada objeto
//! pintado tiene dueños: la pieza cuyo contorno es, la pieza cuyo recorte lo
//! encierra o, si no, las piezas que toca (los textos, por su origen). Lo
//! descartado (el marco del pliego, imágenes y recortes sueltos, el círculo)
//! y los contornos de otras piezas no tienen dueño o tienen otro, así que no
//! salen aunque su caja toque la pieza. Un bloque cuyos objetos son todos de
//! la pieza se copia entero; uno mezclado se abre y se poda por dentro.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lopdf::content::Operation;
use lopdf::{Dictionary, Document, Object, Stream};
use serde::Serialize;

use crate::contenido::{self, Op};
use crate::geom::{self, Matriz};
use crate::pdf_in::{self, Caja, MM_POR_PUNTO, Pagina, Punto, Tipo};
use crate::piezas::{Deteccion, Motivo};

/// Clave privada del diccionario de cada Form: índice de la pieza en
/// [`Deteccion::piezas`] del PDF original.
pub const CLAVE_PIEZA: &str = "DQZPieza";
/// Como [`CLAVE_PIEZA`] para un descarte metido en un grupo: índice en
/// [`Deteccion::descartes`] del PDF original.
pub const CLAVE_DESCARTE: &str = "DQZDescarte";
/// Prefijo del nombre de cada Form en los recursos de la página.
pub const PREFIJO_FORMA: &str = "DQZ";

#[derive(Clone, Debug)]
pub struct OpcionesSalida {
    /// `/UserUnit` de la página de salida; 1 = sin `/UserUnit`.
    pub unidad: f64,
    /// Margen del recorte además de medio trazo, en mm.
    pub margen: f64,
}

impl Default for OpcionesSalida {
    fn default() -> Self {
        OpcionesSalida { unidad: 1.0, margen: 0.1 }
    }
}

/// Una pieza a dibujar: índice en [`Deteccion::piezas`] y matriz rígida de mm
/// de la página original a mm del pliego.
#[derive(Clone, Copy, Debug)]
pub struct Colocacion {
    pub pieza: usize,
    pub matriz: Matriz,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct InformeSalida {
    pub piezas: usize,
    pub ancho_mm: f64,
    pub largo_mm: f64,
    pub unidad: f64,
    pub operaciones_original: usize,
    /// Operaciones copiadas en el Form de cada pieza.
    pub operaciones_por_pieza: Vec<usize>,
    /// Bloques `q … Q` que se abrieron para podar por dentro (suma de todas
    /// las piezas).
    pub bloques_abiertos: usize,
    /// Hojas que mezclan objetos de la pieza con ajenos: se copian enteras.
    pub hojas_mezcladas: usize,
    /// Recortes que además pintan (`W f`) algo ajeno: se copian igual.
    pub recortes_que_pintan_ajeno: usize,
    /// Bytes de contenido de los Forms, sin comprimir.
    pub bytes_contenido: usize,
    /// Nombres de recursos que quedaron, por categoría.
    pub recursos: BTreeMap<String, usize>,
    /// Objetos pintados de la página por destino.
    pub objetos_con_dueno: usize,
    pub objetos_sin_dueno: usize,
    pub advertencias: Vec<String>,
}

impl InformeSalida {
    fn avisar(&mut self, texto: String) {
        if self.advertencias.len() < 50 && !self.advertencias.contains(&texto) {
            self.advertencias.push(texto);
        }
    }
}

/// Reescribe `doc` (el PDF original, ya leído en `pagina` y `det`) como el
/// PDF de salida. Después hay que guardarlo con [`guardar`]. Si falla, `doc`
/// puede quedar a medio cambiar: no se debe usar.
pub fn exportar(
    doc: &mut Document,
    pagina: &Pagina,
    det: &Deteccion,
    colocaciones: &[Colocacion],
    ancho_mm: f64,
    largo_mm: f64,
    op: &OpcionesSalida,
) -> Result<InformeSalida, String> {
    exportar_con_descartes(doc, pagina, det, colocaciones, &[], ancho_mm, largo_mm, op)
}

/// Como [`exportar`], y además dibuja descartes que la usuaria metió en un
/// grupo (`Colocacion::pieza` es el índice en [`Deteccion::descartes`]): cada
/// uno es un Form propio con lo que dibuja y lo que recorta, con la clave
/// [`CLAVE_DESCARTE`] en vez de [`CLAVE_PIEZA`].
#[allow(clippy::too_many_arguments)]
pub fn exportar_con_descartes(
    doc: &mut Document,
    pagina: &Pagina,
    det: &Deteccion,
    colocaciones: &[Colocacion],
    descartes: &[Colocacion],
    ancho_mm: f64,
    largo_mm: f64,
    op: &OpcionesSalida,
) -> Result<InformeSalida, String> {
    for c in descartes {
        let d = det.descartes.get(c.pieza).ok_or_else(|| format!("el descarte {} no existe", c.pieza))?;
        if d.motivo == Motivo::Marco || descarte_va_con_pieza(det, d) {
            return Err(format!("el descarte {} no se puede dibujar suelto", c.pieza));
        }
        verificar_rigida(&c.matriz).map_err(|e| format!("descarte {}: {e}", c.pieza))?;
    }
    let promovidos: Vec<usize> = descartes.iter().map(|c| c.pieza).collect();
    let n_piezas = det.piezas.len();
    if !(op.unidad > 0.0 && op.unidad.is_finite() && op.margen >= 0.0) {
        return Err("opciones de salida inválidas".into());
    }
    if !(ancho_mm > 0.0 && largo_mm > 0.0) {
        return Err("el pliego no tiene tamaño".into());
    }
    if colocaciones.is_empty() {
        return Err("no hay piezas para exportar".into());
    }
    if doc.is_encrypted() || doc.trailer.has(b"Encrypt") {
        return Err("el PDF está cifrado".into());
    }
    for c in colocaciones {
        if c.pieza >= det.piezas.len() {
            return Err(format!("la pieza {} no existe en el PDF", c.pieza));
        }
        verificar_rigida(&c.matriz).map_err(|e| format!("pieza {}: {e}", c.pieza))?;
    }

    let pid = pdf_in::pagina_principal(doc).map_err(|e| e.to_string())?;
    let unidad_in = pdf_in::unidad_de_usuario(doc, pid);
    if (unidad_in - pagina.unidad).abs() > 1e-9 {
        return Err("la página leída no es la de este documento".into());
    }
    let k_in = MM_POR_PUNTO * unidad_in;
    let k_out = MM_POR_PUNTO * op.unidad;

    let (datos, avisos) = pdf_in::contenido_pagina(doc, pid);
    if let Some(a) = avisos.first() {
        return Err((*a).into());
    }
    let (lopdf_ops, completas) = pdf_in::operaciones(&datos);
    if !completas {
        return Err("el contenido de la página tiene partes ilegibles".into());
    }
    let ops = contenido::cortar_y_comparar(&datos, &lopdf_ops)?;

    let mut inf = InformeSalida {
        piezas: colocaciones.len(),
        ancho_mm,
        largo_mm,
        unidad: op.unidad,
        operaciones_original: ops.len(),
        ..Default::default()
    };

    // Árbol del contenido y dueños de cada objeto.
    let mut arbol = Arbol::construir(&ops);
    let duenos = duenos(pagina, det, &promovidos, &mut inf);
    for (i, d) in duenos.iter().enumerate() {
        let Some(d) = d else { continue };
        let o = pagina.objetos[i].operador_pagina;
        match arbol.hoja_de_op.get(o).copied().flatten() {
            Some(h) => arbol.hojas[h].agregar(d),
            None => inf.avisar(format!(
                "un objeto pintado (operación {o}) no cae en ninguna hoja del contenido"
            )),
        }
    }
    let mut raiz = std::mem::replace(&mut arbol.raiz, Nodo::nuevo(Clase::Bloque, 0, 0));
    if !ops.is_empty() {
        arbol.resumir(&mut raiz, &ops);
    }

    // Recursos: el diccionario de la página, como objeto propio.
    let recursos_orig: Dictionary = pdf_in::heredado(doc, pid, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let grupo = doc
        .get_dictionary(pid)
        .ok()
        .and_then(|d| d.get(b"Group").ok())
        .cloned();

    // Contenido de cada Form.
    let mut usados = vec![false; ops.len()];
    // Qué se dibuja: (dueño, matriz, contorno, medio trazo, clave, índice).
    let mut dibujos: Vec<(u32, Matriz, &[Punto], f64, &str, usize)> = colocaciones
        .iter()
        .map(|c| {
            let p = &det.piezas[c.pieza];
            (c.pieza as u32, c.matriz, &p.contorno[..], p.grosor / 2.0, CLAVE_PIEZA, c.pieza)
        })
        .chain(descartes.iter().enumerate().map(|(k, c)| {
            let d = &det.descartes[c.pieza];
            ((n_piezas + k) as u32, c.matriz, &d.contorno[..], 0.5, CLAVE_DESCARTE, c.pieza)
        }))
        .collect();
    // En el orden en que se pintan en el original: lo que se pisa (piezas
    // de un mismo grupo) queda arriba o abajo como estaba.
    let primera_op = |duenio: u32| {
        let objs = match det.piezas.get(duenio as usize) {
            Some(p) => &p.objetos,
            None => &det.descartes[promovidos[duenio as usize - n_piezas]].objetos,
        };
        objs.iter().map(|&o| pagina.objetos[o].operador_pagina).min().unwrap_or(usize::MAX)
    };
    dibujos.sort_by_key(|d| primera_op(d.0));
    let mut formas: Vec<(Vec<u8>, Vec<Punto>)> = Vec::with_capacity(dibujos.len());
    for &(duenio, _, contorno, medio_trazo, _, indice) in &dibujos {
        let mut em = Emision {
            datos: &datos,
            ops: &ops,
            pieza: duenio,
            salida: Vec::new(),
            usados: &mut usados,
            copiadas: 0,
            inf: &mut inf,
        };
        em.hijos(&raiz.hijos);
        let copiadas = em.copiadas;
        let salida = em.salida;
        inf.operaciones_por_pieza.push(copiadas);
        inf.bytes_contenido += salida.len();
        if copiadas == 0 {
            inf.avisar(format!("la pieza {indice} no tiene contenido propio"));
        }
        let recorte = match geom::agrandar(contorno, medio_trazo + op.margen) {
            Some(r) => r,
            None => {
                inf.avisar(format!("no se pudo agrandar el contorno de la pieza {indice}"));
                contorno.to_vec()
            }
        };
        formas.push((salida, recorte));
    }

    // Recursos usados.
    let recursos = podar_recursos(doc, &recursos_orig, &lopdf_ops, &usados, &mut inf);
    let id_recursos = doc.add_object(recursos);

    // Forms y contenido de la página.
    let mut xobjetos = Dictionary::new();
    let mut pagina_txt = String::new();
    for (k, (&(_, matriz, _, _, clave, indice), (salida, recorte))) in dibujos.iter().zip(formas).enumerate() {
        let en_unidades: Vec<Punto> = recorte
            .iter()
            .map(|p| Punto { x: p.x / k_in, y: p.y / k_in })
            .collect();
        let caja = geom::caja(&en_unidades);
        let mut dic = Dictionary::new();
        dic.set("Type", Object::Name(b"XObject".to_vec()));
        dic.set("Subtype", Object::Name(b"Form".to_vec()));
        dic.set("FormType", 1);
        dic.set(
            "BBox",
            Object::Array(
                [caja.xmin - 1.0, caja.ymin - 1.0, caja.xmax + 1.0, caja.ymax + 1.0]
                    .iter()
                    .map(|v| Object::Real(*v))
                    .collect(),
            ),
        );
        dic.set("Resources", id_recursos);
        dic.set(clave, indice as i64);
        let mut flujo = Stream::new(dic, salida);
        flujo.compress().map_err(|e| e.to_string())?;
        let id = doc.add_object(flujo);
        let nombre = format!("{PREFIJO_FORMA}{k}");
        xobjetos.set(nombre.as_bytes(), id);

        // De unidades del original a unidades de la salida.
        let cm = geom::luego(
            geom::luego(escala(k_in), matriz),
            escala(1.0 / k_out),
        );
        if geom::determinante(&cm) <= 0.0 {
            return Err(format!("pieza {indice}: la matriz final espeja"));
        }
        pagina_txt += "q\n";
        pagina_txt += &format!(
            "{} {} {} {} {} {} cm\n",
            num(cm[0], 9),
            num(cm[1], 9),
            num(cm[2], 9),
            num(cm[3], 9),
            num(cm[4], 4),
            num(cm[5], 4)
        );
        for (j, p) in en_unidades.iter().enumerate() {
            let op = if j == 0 { "m" } else { "l" };
            pagina_txt += &format!("{} {} {op}\n", num(p.x, 4), num(p.y, 4));
        }
        pagina_txt += &format!("h W n\n/{nombre} Do\nQ\n");
    }
    let mut contenido_pag = Stream::new(Dictionary::new(), pagina_txt.into_bytes());
    contenido_pag.compress().map_err(|e| e.to_string())?;
    let id_contenido = doc.add_object(contenido_pag);

    // Página nueva en el lugar de la original.
    let raiz_paginas = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"Pages").ok())
        .and_then(|o| o.as_reference().ok())
        .ok_or("el PDF no tiene árbol de páginas")?;
    let mut dic_pag = Dictionary::new();
    dic_pag.set("Type", Object::Name(b"Page".to_vec()));
    dic_pag.set("Parent", raiz_paginas);
    dic_pag.set(
        "MediaBox",
        Object::Array(vec![
            0.into(),
            0.into(),
            Object::Real(ancho_mm / k_out),
            Object::Real(largo_mm / k_out),
        ]),
    );
    let mut rec_pag = Dictionary::new();
    rec_pag.set("XObject", xobjetos);
    dic_pag.set("Resources", rec_pag);
    dic_pag.set("Contents", id_contenido);
    if let Some(g) = grupo {
        dic_pag.set("Group", g);
    }
    if (op.unidad - 1.0).abs() > 1e-12 {
        dic_pag.set("UserUnit", Object::Real(op.unidad));
    }
    doc.objects.insert(pid, Object::Dictionary(dic_pag));

    let mut nodo_paginas = Dictionary::new();
    nodo_paginas.set("Type", Object::Name(b"Pages".to_vec()));
    nodo_paginas.set("Kids", vec![Object::Reference(pid)]);
    nodo_paginas.set("Count", 1);
    doc.objects.insert(raiz_paginas, Object::Dictionary(nodo_paginas));

    // Catálogo: solo lo que sigue valiendo para la página nueva.
    let id_catalogo = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| "el PDF no tiene catálogo")?;
    let catalogo = doc.get_dictionary(id_catalogo).map_err(|e| e.to_string())?;
    let mut nuevo = Dictionary::new();
    for (k, v) in catalogo.iter() {
        if matches!(
            k.as_slice(),
            b"Type" | b"Pages" | b"OCProperties" | b"OutputIntents" | b"Version" | b"Extensions"
                | b"Lang"
        ) {
            nuevo.set(k.clone(), v.clone());
        }
    }
    doc.objects.insert(id_catalogo, Object::Dictionary(nuevo));
    let mut trailer = Dictionary::new();
    for (k, v) in doc.trailer.iter() {
        if matches!(k.as_slice(), b"Root" | b"Info" | b"ID") {
            trailer.set(k.clone(), v.clone());
        }
    }
    doc.trailer = trailer;
    doc.prune_objects();
    Ok(inf)
}

/// Guarda el documento exportado.
pub fn guardar(doc: &mut Document, ruta: &std::path::Path) -> Result<(), String> {
    doc.save(ruta).map(|_| ()).map_err(|e| format!("no se pudo guardar {}: {e}", ruta.display()))
}

pub(crate) fn escala(k: f64) -> Matriz {
    [k, 0.0, 0.0, k, 0.0, 0.0]
}

/// Giro puro con determinante +1 (tolerancia `1e-6`).
pub fn verificar_rigida(m: &Matriz) -> Result<(), String> {
    verificar_rigida_tol(m, 1e-6)
}

pub fn verificar_rigida_tol(m: &Matriz, tol: f64) -> Result<(), String> {
    let det = geom::determinante(m);
    if det < 0.0 {
        return Err("la matriz espeja la pieza".into());
    }
    if (det - 1.0).abs() > tol
        || (m[0] - m[3]).abs() > tol
        || (m[1] + m[2]).abs() > tol
        || !m.iter().all(|v| v.is_finite())
    {
        return Err(format!("la matriz no es un giro con traslación: {m:?}"));
    }
    Ok(())
}

/// Número con hasta `dec` decimales, sin ceros de más ni `-0`.
fn num(x: f64, dec: usize) -> String {
    let mut s = format!("{x:.dec$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

// ---------------------------------------------------------------------------
// Dueños de los objetos.

/// El descarte cae entero adentro de una pieza (caja con sus cuatro esquinas
/// en el contorno): sale con ella. Si no, no sale, salvo que se lo meta en
/// un grupo. Lo `Contenido` siempre va con su pieza; el marco nunca.
pub fn descarte_va_con_pieza(det: &Deteccion, d: &crate::piezas::Descarte) -> bool {
    if d.motivo == Motivo::Contenido {
        return true;
    }
    let esquinas = [
        Punto { x: d.caja.xmin, y: d.caja.ymin },
        Punto { x: d.caja.xmax, y: d.caja.ymin },
        Punto { x: d.caja.xmax, y: d.caja.ymax },
        Punto { x: d.caja.xmin, y: d.caja.ymax },
    ];
    d.motivo != Motivo::Marco
        && det.piezas.iter().any(|p| {
            geom::caja_dentro(&d.caja, &p.caja, 1.0) && geom::contenido(&esquinas, &p.contorno, 1.0)
        })
}

/// Por objeto pintado, las piezas (índices de `det.piezas`) a las que
/// pertenece, ordenadas. `None` para lo que no pinta (recortes, Forms).
fn duenos(
    pagina: &Pagina,
    det: &Deteccion,
    promovidos: &[usize],
    inf: &mut InformeSalida,
) -> Vec<Option<Vec<u32>>> {
    let objetos = &pagina.objetos;
    let mut de_pieza: HashMap<usize, Vec<u32>> = HashMap::new();
    // Los descartes metidos en un grupo son dueños como una pieza más, con
    // índice `piezas.len() + k`.
    let propios = det.piezas.iter().map(|p| &p.objetos).chain(promovidos.iter().map(|&d| &det.descartes[d].objetos));
    for (k, objs) in propios.enumerate() {
        for &o in objs {
            let v = de_pieza.entry(o).or_default();
            if !v.contains(&(k as u32)) {
                v.push(k as u32);
            }
        }
    }
    // Lo descartado que no está dentro de ninguna pieza (marco, imágenes y
    // recortes sueltos, el círculo): ni ello ni lo que recorta sale.
    let mut excluidos: HashSet<usize> = HashSet::new();
    for m in &det.marcos {
        excluidos.extend(m.objetos.iter().copied());
    }
    for (di, d) in det.descartes.iter().enumerate() {
        if d.motivo == Motivo::Contenido || promovidos.contains(&di) {
            continue;
        }
        if !descarte_va_con_pieza(det, d) {
            excluidos.extend(d.objetos.iter().copied());
        }
    }

    let mut r = Vec::with_capacity(objetos.len());
    let mut sin_caja = 0;
    for (i, o) in objetos.iter().enumerate() {
        if matches!(o.tipo, Tipo::Clip { .. } | Tipo::Form) {
            r.push(None);
            continue;
        }
        let d = dueno(i, objetos, det, &de_pieza, &excluidos, &mut sin_caja);
        if d.is_empty() {
            inf.objetos_sin_dueno += 1;
        } else {
            inf.objetos_con_dueno += 1;
        }
        r.push(Some(d));
    }
    if sin_caja > 0 {
        inf.avisar(format!(
            "{sin_caja} sombreados sin recorte (pintan toda la página): se dejan en todas las piezas que tocan"
        ));
    }
    r
}

/// Cuánto puede quedar fuera del contorno el origen de un texto de la pieza.
const TOLERANCIA_TEXTO_MM: f64 = 0.5;

fn dueno(
    i: usize,
    objetos: &[pdf_in::Objeto],
    det: &Deteccion,
    de_pieza: &HashMap<usize, Vec<u32>>,
    excluidos: &HashSet<usize>,
    sin_caja: &mut usize,
) -> Vec<u32> {
    if let Some(v) = de_pieza.get(&i) {
        return v.clone();
    }
    if excluidos.contains(&i) {
        return Vec::new();
    }
    let o = &objetos[i];
    // El recorte más cercano que sea de una pieza o de algo descartado decide.
    let mut visible = o.caja.map(|c| {
        let g = o.grosor / 2.0;
        Caja { xmin: c.xmin - g, ymin: c.ymin - g, xmax: c.xmax + g, ymax: c.ymax + g }
    });
    let mut clip = o.clip;
    let mut pasos = 0;
    while let Some(c) = clip {
        if let Some(v) = de_pieza.get(&c) {
            return v.clone();
        }
        if excluidos.contains(&c) {
            return Vec::new();
        }
        visible = cortar_caja(visible, objetos[c].caja);
        clip = objetos[c].clip;
        pasos += 1;
        if pasos > 10_000 {
            break;
        }
    }
    let mut padre = o.padre;
    pasos = 0;
    while let Some(p) = padre {
        visible = cortar_caja(visible, objetos[p].caja);
        padre = objetos[p].padre;
        pasos += 1;
        if pasos > 64 {
            break;
        }
    }
    let Some(v) = visible else {
        // Sombreado sin ningún recorte.
        *sin_caja += 1;
        return (0..det.piezas.len() as u32).collect();
    };
    if v.xmin > v.xmax || v.ymin > v.ymax {
        return Vec::new();
    }
    let mut r = Vec::new();
    for (k, p) in det.piezas.iter().enumerate() {
        if v.interseccion(&p.caja).is_none() {
            continue;
        }
        let toca = if matches!(o.tipo, Tipo::Texto) {
            // Los textos, por su origen. La letra de talle suele apoyarse en
            // el borde mismo de la pieza, así que se admite un pelo afuera.
            let q = Punto { x: v.xmin, y: v.ymin };
            geom::adentro(q, &p.contorno)
                || geom::distancia_borde(q, &p.contorno) <= TOLERANCIA_TEXTO_MM
        } else {
            caja_toca_poligono(&v, &p.contorno)
        };
        if toca {
            r.push(k as u32);
        }
    }
    r
}

/// Intersección; una caja vacía queda con `xmin > xmax`.
fn cortar_caja(a: Option<Caja>, b: Option<Caja>) -> Option<Caja> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Caja {
            xmin: a.xmin.max(b.xmin),
            ymin: a.ymin.max(b.ymin),
            xmax: a.xmax.min(b.xmax),
            ymax: a.ymax.min(b.ymax),
        }),
        (a, None) => a,
        (None, b) => b,
    }
}

fn caja_toca_poligono(c: &Caja, pol: &[Punto]) -> bool {
    let dentro = |p: &Punto| p.x >= c.xmin && p.x <= c.xmax && p.y >= c.ymin && p.y <= c.ymax;
    if pol.iter().any(dentro) {
        return true;
    }
    if geom::adentro(Punto { x: c.xmin, y: c.ymin }, pol) {
        return true;
    }
    let n = pol.len();
    (0..n).any(|i| segmento_toca_caja(pol[i], pol[(i + 1) % n], c))
}

/// Liang-Barsky.
fn segmento_toca_caja(a: Punto, b: Punto, c: &Caja) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.x - c.xmin),
        (dx, c.xmax - a.x),
        (-dy, a.y - c.ymin),
        (dy, c.ymax - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Árbol del contenido.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clase {
    /// Operación de estado: se copia siempre.
    Estado,
    /// Trazado pintado, texto, `Do`, `sh`, imagen en línea.
    Pinta,
    /// Trazado usado solo como recorte (`W n`): se copia siempre.
    Recorte,
    /// Trazado que recorta y además pinta.
    RecortePinta,
    Bloque,
}

#[derive(Debug)]
struct Nodo {
    clase: Clase,
    /// Operaciones `desde..=hasta`.
    desde: usize,
    hasta: usize,
    /// Índice en `Arbol::hojas`, en las hojas.
    hoja: Option<usize>,
    /// `BT … ET`.
    texto: bool,
    hijos: Vec<Nodo>,
    /// Bloque con su `Q`.
    cerrado: bool,
    /// El contenido marcado (`BMC`/`BDC`/`EMC`) abre y cierra adentro.
    equilibrado: bool,
    /// Unión e intersección de los dueños de los objetos de adentro.
    union: BTreeSet<u32>,
    inter: Option<BTreeSet<u32>>,
}

impl Nodo {
    fn nuevo(clase: Clase, desde: usize, hasta: usize) -> Nodo {
        Nodo {
            clase,
            desde,
            hasta,
            hoja: None,
            texto: false,
            hijos: Vec::new(),
            cerrado: true,
            equilibrado: true,
            union: BTreeSet::new(),
            inter: None,
        }
    }
}

#[derive(Default)]
struct Hoja {
    union: BTreeSet<u32>,
    inter: Option<BTreeSet<u32>>,
}

impl Hoja {
    fn agregar(&mut self, d: &[u32]) {
        self.union.extend(d.iter().copied());
        let d: BTreeSet<u32> = d.iter().copied().collect();
        self.inter = Some(match self.inter.take() {
            None => d,
            Some(i) => i.intersection(&d).copied().collect(),
        });
    }
}

struct Arbol {
    raiz: Nodo,
    hojas: Vec<Hoja>,
    hoja_de_op: Vec<Option<usize>>,
}

const TRAZADO: &[&str] = &["m", "l", "c", "v", "y", "h", "re"];
const PINTURA: &[&str] = &["S", "s", "f", "F", "f*", "B", "B*", "b", "b*", "n"];

impl Arbol {
    fn construir(ops: &[Op]) -> Arbol {
        let n = ops.len();
        let mut a = Arbol {
            raiz: Nodo::nuevo(Clase::Bloque, 0, n.saturating_sub(1)),
            hojas: Vec::new(),
            hoja_de_op: vec![None; n],
        };
        let mut pila: Vec<Nodo> = vec![Nodo::nuevo(Clase::Bloque, 0, n.saturating_sub(1))];
        let hoja = |a: &mut Arbol, mut nodo: Nodo| -> Nodo {
            let h = a.hojas.len();
            a.hojas.push(Hoja::default());
            for k in nodo.desde..=nodo.hasta {
                a.hoja_de_op[k] = Some(h);
            }
            nodo.hoja = Some(h);
            nodo
        };
        let mut i = 0;
        while i < n {
            let op = ops[i].operador.as_str();
            let actual = pila.len() - 1;
            match op {
                "q" => pila.push(Nodo::nuevo(Clase::Bloque, i, i)),
                "Q" => {
                    if pila.len() > 1 {
                        let mut b = pila.pop().expect("hay bloque");
                        b.hasta = i;
                        pila.last_mut().expect("raíz").hijos.push(b);
                    } else {
                        pila[0].hijos.push(Nodo::nuevo(Clase::Estado, i, i));
                    }
                }
                "BT" => {
                    let fin = (i + 1..n).find(|&k| ops[k].operador == "ET").unwrap_or(n - 1);
                    let mut nodo = Nodo::nuevo(Clase::Pinta, i, fin);
                    nodo.texto = true;
                    let nodo = hoja(&mut a, nodo);
                    pila[actual].hijos.push(nodo);
                    i = fin;
                }
                _ if TRAZADO.contains(&op) => {
                    let mut recorta = false;
                    let mut fin = None;
                    let mut j = i + 1;
                    while j < n {
                        let o = ops[j].operador.as_str();
                        if TRAZADO.contains(&o) {
                        } else if o == "W" || o == "W*" {
                            recorta = true;
                        } else if PINTURA.contains(&o) {
                            fin = Some(j);
                            break;
                        } else {
                            break;
                        }
                        j += 1;
                    }
                    match fin {
                        Some(fin) => {
                            let clase = match (recorta, ops[fin].operador == "n") {
                                (true, true) => Clase::Recorte,
                                (true, false) => Clase::RecortePinta,
                                (false, _) => Clase::Pinta,
                            };
                            let nodo = hoja(&mut a, Nodo::nuevo(clase, i, fin));
                            pila[actual].hijos.push(nodo);
                            i = fin;
                        }
                        None => {
                            // Trazado sin pintar: se copia como estado.
                            for k in i..j {
                                pila[actual].hijos.push(Nodo::nuevo(Clase::Estado, k, k));
                            }
                            i = j - 1;
                        }
                    }
                }
                "Do" | "sh" | "BI" => {
                    let nodo = hoja(&mut a, Nodo::nuevo(Clase::Pinta, i, i));
                    pila[actual].hijos.push(nodo);
                }
                _ => pila[actual].hijos.push(Nodo::nuevo(Clase::Estado, i, i)),
            }
            i += 1;
        }
        while pila.len() > 1 {
            let mut b = pila.pop().expect("hay bloque");
            b.hasta = n - 1;
            b.cerrado = false;
            pila.last_mut().expect("raíz").hijos.push(b);
        }
        a.raiz = pila.pop().expect("raíz");
        a
    }

    /// Calcula unión, intersección y equilibrio de marcas de cada nodo.
    fn resumir(&self, nodo: &mut Nodo, ops: &[Op]) {
        if let Some(h) = nodo.hoja {
            nodo.union = self.hojas[h].union.clone();
            nodo.inter = self.hojas[h].inter.clone();
            return;
        }
        if nodo.clase != Clase::Bloque {
            return;
        }
        let mut union = BTreeSet::new();
        let mut inter: Option<BTreeSet<u32>> = None;
        for h in &mut nodo.hijos {
            self.resumir(h, ops);
            union.extend(h.union.iter().copied());
            if let Some(i) = &h.inter {
                inter = Some(match inter.take() {
                    None => i.clone(),
                    Some(a) => a.intersection(i).copied().collect(),
                });
            }
        }
        nodo.union = union;
        nodo.inter = inter;
        let mut marcas = 0i64;
        let mut equilibrado = true;
        for o in &ops[nodo.desde..=nodo.hasta.min(ops.len().saturating_sub(1))] {
            match o.operador.as_str() {
                "BMC" | "BDC" => marcas += 1,
                "EMC" => {
                    marcas -= 1;
                    if marcas < 0 {
                        equilibrado = false;
                    }
                }
                _ => {}
            }
        }
        nodo.equilibrado = equilibrado && marcas == 0;
    }
}

/// Operadores de texto que no dejan estado después de `ET`.
const SOLO_TEXTO: &[&str] = &["BT", "ET", "Tj", "TJ", "'", "\"", "Td", "TD", "Tm", "T*"];

struct Emision<'a> {
    datos: &'a [u8],
    ops: &'a [Op],
    pieza: u32,
    salida: Vec<u8>,
    usados: &'a mut [bool],
    copiadas: usize,
    inf: &'a mut InformeSalida,
}

impl Emision<'_> {
    fn rango(&mut self, desde: usize, hasta: usize) {
        self.salida
            .extend_from_slice(&self.datos[self.ops[desde].inicio..self.ops[hasta].fin]);
        self.salida.push(b'\n');
        for k in desde..=hasta {
            self.usados[k] = true;
        }
        self.copiadas += hasta + 1 - desde;
    }

    fn hijos(&mut self, hijos: &[Nodo]) {
        let p = self.pieza;
        for h in hijos {
            match h.clase {
                Clase::Estado | Clase::Recorte => self.rango(h.desde, h.hasta),
                Clase::RecortePinta => {
                    if !h.union.contains(&p) && !h.union.is_empty() {
                        self.inf.recortes_que_pintan_ajeno += 1;
                    }
                    self.rango(h.desde, h.hasta);
                }
                Clase::Pinta => {
                    if h.union.contains(&p) {
                        if !h.inter.as_ref().is_some_and(|i| i.contains(&p)) {
                            self.inf.hojas_mezcladas += 1;
                        }
                        self.rango(h.desde, h.hasta);
                    } else if h.texto {
                        // El estado que se fija dentro de BT … ET sigue después.
                        for k in h.desde..=h.hasta {
                            let o = self.ops[k].operador.as_str();
                            if o == "\"" {
                                self.inf.avisar("texto podado con `\"`: su espaciado no se conserva".into());
                            }
                            if !SOLO_TEXTO.contains(&o) {
                                self.rango(k, k);
                            }
                        }
                    }
                }
                Clase::Bloque => {
                    let propio = h.union.contains(&p);
                    if !propio && h.cerrado && h.equilibrado {
                        continue;
                    }
                    let puro = h.inter.as_ref().is_some_and(|i| i.contains(&p));
                    if propio && puro {
                        self.rango(h.desde, h.hasta);
                    } else {
                        self.inf.bloques_abiertos += 1;
                        self.rango(h.desde, h.desde);
                        self.hijos(&h.hijos);
                        if h.cerrado {
                            self.rango(h.hasta, h.hasta);
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Recursos.

/// Categoría de recurso y nombre que usa una operación.
pub(crate) fn recurso_usado(op: &Operation) -> Option<(&'static str, Vec<u8>)> {
    let nombre = |k: usize| op.operands.get(k).and_then(|o| o.as_name().ok()).map(<[u8]>::to_vec);
    match op.operator.as_str() {
        "gs" => Some(("ExtGState", nombre(0)?)),
        "Do" => Some(("XObject", nombre(0)?)),
        "CS" | "cs" => Some(("ColorSpace", nombre(0)?)),
        "SCN" | "scn" => Some(("Pattern", op.operands.last()?.as_name().ok()?.to_vec())),
        "sh" => Some(("Shading", nombre(0)?)),
        "Tf" => Some(("Font", nombre(0)?)),
        "BDC" | "DP" => Some(("Properties", nombre(1)?)),
        "BI" => {
            let s = op.operands.first()?.as_stream().ok()?;
            let cs = s.dict.get(b"CS").or_else(|_| s.dict.get(b"ColorSpace")).ok()?;
            Some(("ColorSpace", cs.as_name().ok()?.to_vec()))
        }
        _ => None,
    }
}

/// Categorías cuyos nombres se podan; las demás se copian enteras.
const PODABLES: &[&str] = &["ExtGState", "XObject", "ColorSpace", "Pattern", "Shading", "Font", "Properties"];

fn podar_recursos(
    doc: &Document,
    orig: &Dictionary,
    lopdf_ops: &[Operation],
    usados: &[bool],
    inf: &mut InformeSalida,
) -> Dictionary {
    let mut nombres: HashMap<&'static str, BTreeSet<Vec<u8>>> = HashMap::new();
    for (i, op) in lopdf_ops.iter().enumerate() {
        if usados[i] {
            if let Some((cat, n)) = recurso_usado(op) {
                nombres.entry(cat).or_default().insert(n);
            }
        }
    }
    // Los espacios de color por defecto se usan sin nombrarlos.
    let defecto = nombres.entry("ColorSpace").or_default();
    for n in [&b"DefaultGray"[..], b"DefaultRGB", b"DefaultCMYK"] {
        defecto.insert(n.to_vec());
    }

    let mut r = Dictionary::new();
    for (cat, valor) in orig.iter() {
        let nombre_cat = String::from_utf8_lossy(cat).into_owned();
        let Some(pod) = PODABLES.iter().find(|c| c.as_bytes() == cat.as_slice()) else {
            r.set(cat.clone(), valor.clone());
            continue;
        };
        let Ok((_, Object::Dictionary(d))) = doc.dereference(valor) else {
            r.set(cat.clone(), valor.clone());
            continue;
        };
        let quedan = nombres.get(pod).cloned().unwrap_or_default();
        let mut nuevo = Dictionary::new();
        for (n, v) in d.iter() {
            if quedan.contains(n) {
                nuevo.set(n.clone(), v.clone());
            }
        }
        if !nuevo.is_empty() {
            inf.recursos.insert(nombre_cat, nuevo.len());
            r.set(cat.clone(), nuevo);
        }
    }
    for (cat, ns) in &nombres {
        let d = orig
            .get(cat.as_bytes())
            .ok()
            .and_then(|o| doc.dereference(o).ok())
            .and_then(|(_, o)| o.as_dict().ok());
        for n in ns {
            let falta = d.is_none_or(|d| !d.has(n));
            let por_defecto = *cat == "ColorSpace" && n.starts_with(b"Default");
            let de_dispositivo = *cat == "ColorSpace"
                && matches!(n.as_slice(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern" | b"G" | b"RGB" | b"CMYK");
            if falta && !por_defecto && !de_dispositivo {
                inf.avisar(format!(
                    "el contenido usa /{} /{} que no está en los recursos originales",
                    cat,
                    String::from_utf8_lossy(n)
                ));
            }
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeros_sin_ceros_de_mas() {
        assert_eq!(num(-1.2246467991473532e-16, 9), "0");
        assert_eq!(num(1.0, 9), "1");
        assert_eq!(num(-12.345, 4), "-12.345");
    }

    #[test]
    fn segmento_y_caja() {
        let c = Caja { xmin: 0.0, ymin: 0.0, xmax: 1.0, ymax: 1.0 };
        assert!(segmento_toca_caja(Punto { x: -1.0, y: 0.5 }, Punto { x: 2.0, y: 0.5 }, &c));
        assert!(!segmento_toca_caja(Punto { x: -1.0, y: 2.0 }, Punto { x: 2.0, y: 2.5 }, &c));
    }
}
