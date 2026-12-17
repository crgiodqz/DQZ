//! Verificación estructural del PDF de salida contra el original (PLAN.md
//! §4, verificación 1) y lectura de la salida para la comparación visual.
//!
//! API para la comparación visual: [`piezas_para_comparar`] devuelve, por
//! pieza dibujada, su contorno en el original (mm de página, espacio de
//! usuario, `y` hacia arriba), la matriz rígida que lo lleva a mm del pliego
//! de salida y el recorte usado. Para pasar de mm a puntos de cada página:
//! dividir por `25,4/72 · unidad` (`unidad_original` o `unidad_salida`).

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::contenido;
use crate::geom::{self, Matriz};
use crate::pdf_in::{self, MM_POR_PUNTO, Punto};
use crate::pdf_out::{self, CLAVE_DESCARTE, CLAVE_PIEZA};
use crate::piezas::{self, Opciones};

/// Una pieza dibujada en la salida.
#[derive(Clone, Debug, Serialize)]
pub struct PiezaSalida {
    /// Índice en `piezas::detectar(original).piezas` (o en `.descartes`, si
    /// `descarte`).
    pub pieza: usize,
    /// Es un descarte que la usuaria metió en un grupo.
    pub descarte: bool,
    /// Nombre del Form en los recursos de la página de salida.
    pub forma: String,
    /// `cm` tal como está en la página: de unidades del original a unidades
    /// de la salida.
    pub cm: Matriz,
    /// De mm de la página original a mm del pliego.
    pub matriz: Matriz,
    /// Recorte (contorno agrandado ½ trazo) en mm de la página original.
    pub recorte: Vec<Punto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Salida {
    /// `/UserUnit` de la página de salida (1 si no tiene).
    pub unidad: f64,
    /// Tamaño del pliego en mm.
    pub ancho: f64,
    pub largo: f64,
    pub piezas: Vec<PiezaSalida>,
    /// Operadores del contenido de la página que no son los del envoltorio
    /// `q cm m l h W n Do Q`.
    pub operadores_extra: Vec<String>,
}

/// Lee la página de un PDF exportado por [`pdf_out::exportar`].
/// `unidad_original` es el `/UserUnit` de la página original.
pub fn leer_salida(salida: &Document, unidad_original: f64) -> Result<Salida, String> {
    let pid = pdf_in::pagina_principal(salida).map_err(|e| e.to_string())?;
    let unidad = pdf_in::unidad_de_usuario(salida, pid);
    let (k_in, k_out) = (MM_POR_PUNTO * unidad_original, MM_POR_PUNTO * unidad);
    let caja = pdf_in::heredado(salida, pid, b"MediaBox")
        .and_then(|o| o.as_array().ok())
        .filter(|a| a.len() == 4)
        .map(|a| a.iter().map(|v| v.as_float().unwrap_or(0.0) as f64).collect::<Vec<_>>())
        .ok_or("la salida no tiene MediaBox")?;
    let xobjetos = pdf_in::heredado(salida, pid, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .and_then(|r| r.get(b"XObject").ok())
        .and_then(|o| salida.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .ok_or("la página de salida no tiene XObjects")?;

    let (datos, avisos) = pdf_in::contenido_pagina(salida, pid);
    if let Some(a) = avisos.first() {
        return Err((*a).into());
    }
    let (ops, completas) = pdf_in::operaciones(&datos);
    if !completas {
        return Err("el contenido de la página de salida es ilegible".into());
    }
    let mut piezas = Vec::new();
    let mut extra = Vec::new();
    let mut cm: Option<Matriz> = None;
    let mut recorte: Vec<Punto> = Vec::new();
    for op in &ops {
        let nums: Vec<f64> = op.operands.iter().filter_map(|o| o.as_float().ok()).map(f64::from).collect();
        match op.operator.as_str() {
            "q" => {
                cm = None;
                recorte.clear();
            }
            "cm" if nums.len() == 6 => cm = Some([nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]]),
            "m" | "l" if nums.len() == 2 => recorte.push(Punto { x: nums[0] * k_in, y: nums[1] * k_in }),
            "h" | "W" | "n" | "Q" => {}
            "Do" => {
                let nombre = op
                    .operands
                    .first()
                    .and_then(|o| o.as_name().ok())
                    .ok_or("Do sin nombre")?;
                let forma = xobjetos
                    .get(nombre)
                    .ok()
                    .and_then(|o| salida.dereference(o).ok())
                    .and_then(|(_, o)| o.as_stream().ok())
                    .ok_or("Do de un Form que no está")?;
                let de = |clave: &str| forma.dict.get(clave.as_bytes()).and_then(Object::as_i64).ok();
                let (pieza, descarte) = match (de(CLAVE_PIEZA), de(CLAVE_DESCARTE)) {
                    (Some(p), None) => (p, false),
                    (None, Some(d)) => (d, true),
                    _ => return Err("un Form de la salida no dice qué pieza es".into()),
                };
                let cm = cm.ok_or("Do sin cm")?;
                let matriz = geom::luego(
                    geom::luego(pdf_out::escala(1.0 / k_in), cm),
                    pdf_out::escala(k_out),
                );
                piezas.push(PiezaSalida {
                    pieza: pieza as usize,
                    descarte,
                    forma: String::from_utf8_lossy(nombre).into_owned(),
                    cm,
                    matriz,
                    recorte: std::mem::take(&mut recorte),
                });
            }
            otro => extra.push(otro.to_owned()),
        }
    }
    Ok(Salida {
        unidad,
        ancho: (caja[2] - caja[0]) * k_out,
        largo: (caja[3] - caja[1]) * k_out,
        piezas,
        operadores_extra: extra,
    })
}

/// Lo que necesita la comparación visual, por pieza.
#[derive(Clone, Debug, Serialize)]
pub struct PiezaComparable {
    pub pieza: usize,
    /// Contorno real en mm de la página original.
    pub contorno: Vec<Punto>,
    /// De mm de la página original a mm del pliego de salida.
    pub matriz: Matriz,
    /// Recorte usado en la salida, en mm de la página original.
    pub recorte: Vec<Punto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Comparables {
    pub unidad_original: f64,
    pub unidad_salida: f64,
    /// Pliego en mm.
    pub ancho: f64,
    pub largo: f64,
    pub piezas: Vec<PiezaComparable>,
}

/// Por pieza dibujada: contorno original, matriz y recorte.
pub fn piezas_para_comparar(original: &Document, salida: &Document) -> Result<Comparables, String> {
    let pagina = pdf_in::leer_documento(original).map_err(|e| e.to_string())?;
    let det = piezas::detectar(&pagina, &Opciones::default());
    let s = leer_salida(salida, pagina.unidad)?;
    let piezas = s
        .piezas
        .iter()
        .map(|p| {
            let contorno = if p.descarte {
                det.descartes.get(p.pieza).map(|d| &d.contorno)
            } else {
                det.piezas.get(p.pieza).map(|o| &o.contorno)
            }
            .ok_or_else(|| format!("la pieza {} no está en el original", p.pieza))?;
            Ok(PiezaComparable {
                pieza: p.pieza,
                contorno: contorno.clone(),
                matriz: p.matriz,
                recorte: p.recorte.clone(),
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Comparables {
        unidad_original: pagina.unidad,
        unidad_salida: s.unidad,
        ancho: s.ancho,
        largo: s.largo,
        piezas,
    })
}

// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
pub struct PiezaVerificada {
    pub pieza: usize,
    pub operaciones: usize,
    /// Todas las operaciones del Form salen del original, en orden y sin
    /// cambiar un byte.
    pub del_original: bool,
    pub rigida: bool,
    /// El recorte contiene al contorno real (no lo corta).
    pub recorte_contiene: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct VerificacionSalida {
    pub piezas: Vec<PiezaVerificada>,
    /// Recursos (con todo su grafo) comparados contra el original.
    pub objetos_comparados: usize,
    pub streams_comparados: usize,
    pub bytes_comparados: u64,
    /// SHA-256 de todos los streams de recursos, en orden de visita: igual
    /// en el original y en la salida.
    pub huella_recursos: String,
    pub diferencias_recursos: Vec<String>,
    /// Nombres usados por los Forms que faltan en sus recursos.
    pub nombres_faltantes: Vec<String>,
    pub espacios_de_color_nuevos: Vec<String>,
    pub catalogo_ok: bool,
    pub grupo_ok: bool,
    pub contenido_pagina_ok: bool,
    /// Reanálisis de la salida con `pdf_in` y `piezas`.
    pub piezas_detectadas: usize,
    pub piezas_coinciden: usize,
    /// Mayor distancia de Hausdorff entre un contorno esperado y el detectado.
    pub desvio_max_mm: f64,
    /// Largo y ancho medidos sobre los contornos detectados en la salida.
    pub largo_detectado: f64,
    pub ancho_detectado: f64,
    pub largo_pagina: f64,
    pub ancho_pagina: f64,
    pub ok: bool,
    pub errores: Vec<String>,
}

/// Verifica la salida contra el original. `Err` solo si no se puede leer.
pub fn verificar_salida(original: &Document, salida: &Document) -> Result<VerificacionSalida, String> {
    let mut v = VerificacionSalida::default();
    let pagina_orig = pdf_in::leer_documento(original).map_err(|e| e.to_string())?;
    let s = leer_salida(salida, pagina_orig.unidad)?;
    v.largo_pagina = s.largo;
    v.ancho_pagina = s.ancho;
    v.contenido_pagina_ok = s.operadores_extra.is_empty();
    if !v.contenido_pagina_ok {
        v.errores.push(format!("operadores de más en la página: {:?}", s.operadores_extra));
    }

    // Recursos de la página: solo los Forms de las piezas.
    let pid_o = pdf_in::pagina_principal(original).map_err(|e| e.to_string())?;
    let pid_s = pdf_in::pagina_principal(salida).map_err(|e| e.to_string())?;
    let rec_pag = pdf_in::heredado(salida, pid_s, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    if rec_pag.iter().any(|(k, _)| k.as_slice() != b"XObject") {
        v.espacios_de_color_nuevos.push("la página de salida tiene recursos propios además de los Forms".into());
    }

    // Contenido original cortado en operaciones.
    let (datos_o, _) = pdf_in::contenido_pagina(original, pid_o);
    let (ops_lopdf, _) = pdf_in::operaciones(&datos_o);
    let ops_o = contenido::cortar_y_comparar(&datos_o, &ops_lopdf)?;
    let trozos_o: Vec<&[u8]> = ops_o.iter().map(|o| &datos_o[o.inicio..o.fin]).collect();
    let rec_orig = pdf_in::heredado(original, pid_o, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();

    let pagina_det = piezas::detectar(&pagina_orig, &Opciones::default());
    let mut cmp = Comparador::new(original, salida);
    let mut recursos_vistos: HashSet<ObjectId> = HashSet::new();
    for p in &s.piezas {
        let forma = forma_de(salida, pid_s, &p.forma)?;
        let mut pv = PiezaVerificada { pieza: p.pieza, ..Default::default() };

        // Operaciones del Form: subsecuencia del original, byte a byte.
        let datos = if forma.dict.has(b"Filter") {
            forma.decompressed_content().map_err(|e| e.to_string())?
        } else {
            forma.content.clone()
        };
        let (ops_l, completas) = pdf_in::operaciones(&datos);
        let ops = contenido::cortar_y_comparar(&datos, &ops_l)?;
        pv.operaciones = ops.len();
        let mut j = 0;
        let mut todas = completas;
        for o in &ops {
            let t = &datos[o.inicio..o.fin];
            while j < trozos_o.len() && trozos_o[j] != t {
                j += 1;
            }
            if j == trozos_o.len() {
                todas = false;
                break;
            }
            j += 1;
        }
        pv.del_original = todas;
        if !todas {
            v.errores.push(format!("pieza {}: hay operaciones que no salen del original", p.pieza));
        }

        // Recursos del Form contra los de la página original.
        let rec = forma
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|o| salida.dereference(o).ok())
            .map(|(id, o)| (id, o.as_dict().ok().cloned().unwrap_or_default()));
        let Some((id_rec, rec)) = rec else {
            v.errores.push(format!("pieza {}: el Form no tiene recursos", p.pieza));
            continue;
        };
        if id_rec.is_none_or(|id| recursos_vistos.insert(id)) {
            comparar_recursos(&mut cmp, &rec_orig, &rec, original, salida);
        }
        for op in &ops_l {
            if let Some((cat, n)) = pdf_out::recurso_usado(op) {
                let esta = rec
                    .get(cat.as_bytes())
                    .ok()
                    .and_then(|o| salida.dereference(o).ok())
                    .and_then(|(_, o)| o.as_dict().ok())
                    .is_some_and(|d| d.has(&n));
                let dispositivo = cat == "ColorSpace"
                    && matches!(n.as_slice(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern" | b"G" | b"RGB" | b"CMYK");
                if !esta && !dispositivo {
                    let t = format!("/{cat} /{}", String::from_utf8_lossy(&n));
                    if !v.nombres_faltantes.contains(&t) {
                        v.nombres_faltantes.push(t);
                    }
                }
            }
        }
        if forma.dict.has(b"Group") {
            v.espacios_de_color_nuevos.push(format!("pieza {}: el Form tiene /Group propio", p.pieza));
        }

        pv.rigida = pdf_out::verificar_rigida_tol(&p.matriz, 1e-5).is_ok() && geom::determinante(&p.cm) > 0.0;
        if !pv.rigida {
            v.errores.push(format!("pieza {}: matriz no rígida o espejada {:?}", p.pieza, p.matriz));
        }
        let contorno = if p.descarte {
            pagina_det.descartes.get(p.pieza).map(|d| &d.contorno)
        } else {
            pagina_det.piezas.get(p.pieza).map(|o| &o.contorno)
        };
        pv.recorte_contiene = contorno.is_some_and(|c| geom::contenido(c, &p.recorte, 0.01));
        if !pv.recorte_contiene {
            v.errores.push(format!("pieza {}: el recorte corta el contorno", p.pieza));
        }
        v.piezas.push(pv);
    }
    v.objetos_comparados = cmp.objetos;
    v.streams_comparados = cmp.streams;
    v.bytes_comparados = cmp.bytes;
    v.diferencias_recursos = cmp.diferencias;
    v.espacios_de_color_nuevos.extend(cmp.colores_distintos);
    let mut h = Sha256::new();
    for x in &cmp.huellas {
        h.update(x);
    }
    v.huella_recursos = hex(&h.finalize());

    // Catálogo y grupo de transparencia.
    let cat_o = original.catalog().map_err(|e| e.to_string())?;
    let cat_s = salida.catalog().map_err(|e| e.to_string())?;
    let mut cat_cmp = Comparador::new(original, salida);
    v.catalogo_ok = [&b"OCProperties"[..], b"OutputIntents"].iter().all(|k| {
        match (cat_o.get(k), cat_s.get(k)) {
            (Ok(a), Ok(b)) => cat_cmp.igual(a, b, &String::from_utf8_lossy(k)),
            (Err(_), Err(_)) => true,
            _ => false,
        }
    });
    let grupo_o = original.get_dictionary(pid_o).ok().and_then(|d| d.get(b"Group").ok());
    let grupo_s = salida.get_dictionary(pid_s).ok().and_then(|d| d.get(b"Group").ok());
    v.grupo_ok = match (grupo_o, grupo_s) {
        (Some(a), Some(b)) => cat_cmp.igual(a, b, "Group"),
        (None, None) => true,
        _ => false,
    };
    if !v.grupo_ok {
        v.espacios_de_color_nuevos.push("el /Group de la página cambió".into());
    }
    if !v.catalogo_ok {
        v.errores.push("/OCProperties u /OutputIntents no coinciden con el original".into());
    }

    // Reanálisis de la salida.
    let pagina_s = pdf_in::leer_documento(salida).map_err(|e| e.to_string())?;
    let det_s = piezas::detectar(&pagina_s, &Opciones::default());
    v.piezas_detectadas = det_s.piezas.len();
    let mut usadas = vec![false; det_s.piezas.len()];
    // Los descartes metidos en un grupo se vuelven a leer como descartes.
    let dibujadas = s.piezas.iter().filter(|p| !p.descarte).count();
    for p in s.piezas.iter().filter(|p| !p.descarte) {
        let Some(orig) = pagina_det.piezas.get(p.pieza) else { continue };
        let esperado = geom::transformar(&p.matriz, &orig.contorno);
        let c = geom::caja(&esperado);
        let mejor = det_s
            .piezas
            .iter()
            .enumerate()
            .filter(|(k, d)| !usadas[*k] && geom::distancia_cajas(&d.caja, &c) < 5.0)
            .map(|(k, d)| (k, geom::hausdorff_rapida(&esperado, &d.contorno, 2.0)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((k, d)) = mejor.filter(|m| m.1 <= 1.0) {
            usadas[k] = true;
            v.piezas_coinciden += 1;
            v.desvio_max_mm = v.desvio_max_mm.max(d);
        }
    }
    if let Some(c) = det_s.piezas.iter().map(|p| p.caja).reduce(|a, b| a.union(&b)) {
        v.largo_detectado = c.ymax - c.ymin;
        v.ancho_detectado = c.xmax - c.xmin;
    }
    if v.piezas_detectadas != dibujadas || v.piezas_coinciden != dibujadas {
        v.errores.push(format!(
            "reanálisis: {} piezas detectadas, {} coinciden, {} dibujadas",
            v.piezas_detectadas, v.piezas_coinciden, dibujadas
        ));
    }
    if !v.diferencias_recursos.is_empty() {
        v.errores.push(format!("{} recursos distintos del original", v.diferencias_recursos.len()));
    }
    if !v.nombres_faltantes.is_empty() {
        v.errores.push(format!("faltan recursos: {:?}", v.nombres_faltantes));
    }
    if !v.espacios_de_color_nuevos.is_empty() {
        v.errores.push(format!("color: {:?}", v.espacios_de_color_nuevos));
    }
    v.ok = v.errores.is_empty();
    Ok(v)
}

fn forma_de<'a>(doc: &'a Document, pagina: ObjectId, nombre: &str) -> Result<&'a lopdf::Stream, String> {
    pdf_in::heredado(doc, pagina, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .and_then(|r| r.get(b"XObject").ok())
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .and_then(|x| x.get(nombre.as_bytes()).ok())
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_stream().ok())
        .ok_or_else(|| format!("no está el Form {nombre}"))
}

/// Cada nombre de los recursos de la salida tiene que estar en los de la
/// página original con el mismo valor (todo su grafo).
fn comparar_recursos(cmp: &mut Comparador, orig: &Dictionary, sal: &Dictionary, d_o: &Document, d_s: &Document) {
    for (cat, valor) in sal.iter() {
        let c = String::from_utf8_lossy(cat).into_owned();
        let Ok(valor_o) = orig.get(cat) else {
            cmp.diferencias.push(format!("/{c} no está en el original"));
            continue;
        };
        let (Ok((_, Object::Dictionary(ds))), Ok((_, Object::Dictionary(dor)))) =
            (d_s.dereference(valor), d_o.dereference(valor_o))
        else {
            cmp.igual(valor_o, valor, &c);
            continue;
        };
        for (n, v) in ds.iter() {
            let ruta = format!("/{c}/{}", String::from_utf8_lossy(n));
            match dor.get(n) {
                Ok(vo) => {
                    cmp.en_color = c == "ColorSpace";
                    let antes = cmp.diferencias.len();
                    cmp.igual(vo, v, &ruta);
                    if cmp.en_color && cmp.diferencias.len() > antes {
                        cmp.colores_distintos.push(ruta.clone());
                    }
                    cmp.en_color = false;
                }
                Err(_) => {
                    cmp.diferencias.push(format!("{ruta} no está en el original"));
                    if c == "ColorSpace" {
                        cmp.colores_distintos.push(ruta);
                    }
                }
            }
        }
    }
}

struct Comparador<'a> {
    a: &'a Document,
    b: &'a Document,
    vistos: HashMap<ObjectId, ObjectId>,
    objetos: usize,
    streams: usize,
    bytes: u64,
    huellas: Vec<[u8; 32]>,
    diferencias: Vec<String>,
    colores_distintos: Vec<String>,
    en_color: bool,
}

impl<'a> Comparador<'a> {
    fn new(a: &'a Document, b: &'a Document) -> Self {
        Comparador {
            a,
            b,
            vistos: HashMap::new(),
            objetos: 0,
            streams: 0,
            bytes: 0,
            huellas: Vec::new(),
            diferencias: Vec::new(),
            colores_distintos: Vec::new(),
            en_color: false,
        }
    }

    fn diferente(&mut self, ruta: &str, que: &str) -> bool {
        if self.diferencias.len() < 200 {
            self.diferencias.push(format!("{ruta}: {que}"));
        }
        false
    }

    /// `x` del original contra `y` de la salida.
    fn igual(&mut self, x: &Object, y: &Object, ruta: &str) -> bool {
        match (x, y) {
            (Object::Reference(ia), Object::Reference(ib)) => {
                if let Some(prev) = self.vistos.get(ia) {
                    return *prev == *ib || self.diferente(ruta, "referencia a otro objeto");
                }
                self.vistos.insert(*ia, *ib);
                match (self.a.get_object(*ia), self.b.get_object(*ib)) {
                    (Ok(oa), Ok(ob)) => {
                        self.objetos += 1;
                        self.igual(oa, ob, ruta)
                    }
                    _ => self.diferente(ruta, "referencia rota"),
                }
            }
            (Object::Reference(ia), _) => match self.a.get_object(*ia) {
                Ok(oa) => self.igual(oa, y, ruta),
                Err(_) => self.diferente(ruta, "referencia rota"),
            },
            (_, Object::Reference(ib)) => match self.b.get_object(*ib) {
                Ok(ob) => self.igual(x, ob, ruta),
                Err(_) => self.diferente(ruta, "referencia rota"),
            },
            (Object::Dictionary(a), Object::Dictionary(b)) => self.diccionarios(a, b, ruta),
            (Object::Stream(a), Object::Stream(b)) => {
                let ok = self.diccionarios(&a.dict, &b.dict, ruta);
                let (mut ha, mut hb) = ([0u8; 32], [0u8; 32]);
                ha.copy_from_slice(&Sha256::digest(&a.content));
                hb.copy_from_slice(&Sha256::digest(&b.content));
                self.streams += 1;
                self.bytes += b.content.len() as u64;
                self.huellas.push(hb);
                if ha != hb {
                    return self.diferente(ruta, "los bytes del stream cambiaron");
                }
                ok
            }
            (Object::Array(a), Object::Array(b)) => {
                if a.len() != b.len() {
                    return self.diferente(ruta, "arreglo de otro largo");
                }
                let mut ok = true;
                for (k, (p, q)) in a.iter().zip(b).enumerate() {
                    ok &= self.igual(p, q, &format!("{ruta}[{k}]"));
                }
                ok
            }
            _ => x == y || self.diferente(ruta, &format!("{x:?} contra {y:?}")),
        }
    }

    fn diccionarios(&mut self, a: &Dictionary, b: &Dictionary, ruta: &str) -> bool {
        let mut ok = true;
        for (k, va) in a.iter() {
            if k.as_slice() == b"Length" {
                continue;
            }
            let r = format!("{ruta}/{}", String::from_utf8_lossy(k));
            match b.get(k) {
                Ok(vb) => ok &= self.igual(va, vb, &r),
                Err(_) => ok = self.diferente(&r, "falta en la salida"),
            }
        }
        for (k, _) in b.iter() {
            if k.as_slice() != b"Length" && !a.has(k) {
                ok = self.diferente(&format!("{ruta}/{}", String::from_utf8_lossy(k)), "sobra en la salida");
            }
        }
        ok
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SHA-256 de un archivo, en hexadecimal.
pub fn huella_archivo(ruta: &std::path::Path) -> std::io::Result<String> {
    let datos = std::fs::read(ruta)?;
    Ok(hex(&Sha256::digest(&datos)))
}
