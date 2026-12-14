//! Lectura del PDF: interpreta el contenido de la página y devuelve los objetos
//! pintados, en orden de pintado (PLAN.md §3.1).
//!
//! Todas las coordenadas están en milímetros, en el espacio de usuario de la
//! página (origen abajo a la izquierda, `y` hacia arriba), sin recortar al
//! MediaBox y sin aplicar `/Rotate`. `/UserUnit` sí se aplica.
//!
//! El PDF es dato no confiable: hay límites de profundidad, de cantidad de
//! operadores y de tamaño descomprimido, y lo que no se entiende se anota en
//! [`Pagina::advertencias`].

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::rc::Rc;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

/// Error máximo al aplanar curvas, en mm.
pub const TOLERANCIA_MM: f64 = 0.2;

pub const MM_POR_PUNTO: f64 = 25.4 / 72.0;
const MAX_DESCOMPRIMIDO: usize = 512 << 20;
const MAX_PROFUNDIDAD_FORM: usize = 32;
const MAX_OPERADORES: usize = 20_000_000;
const MAX_OBJETOS: usize = 2_000_000;
const MAX_ADVERTENCIAS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Punto {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Caja {
    pub xmin: f64,
    pub ymin: f64,
    pub xmax: f64,
    pub ymax: f64,
}

impl Caja {
    pub fn ancho(&self) -> f64 {
        self.xmax - self.xmin
    }

    pub fn alto(&self) -> f64 {
        self.ymax - self.ymin
    }

    pub fn union(&self, o: &Caja) -> Caja {
        Caja {
            xmin: self.xmin.min(o.xmin),
            ymin: self.ymin.min(o.ymin),
            xmax: self.xmax.max(o.xmax),
            ymax: self.ymax.max(o.ymax),
        }
    }

    /// `None` si no se tocan.
    pub fn interseccion(&self, o: &Caja) -> Option<Caja> {
        let c = Caja {
            xmin: self.xmin.max(o.xmin),
            ymin: self.ymin.max(o.ymin),
            xmax: self.xmax.min(o.xmax),
            ymax: self.ymax.min(o.ymax),
        };
        (c.xmin <= c.xmax && c.ymin <= c.ymax).then_some(c)
    }

    pub fn de_puntos<'a>(puntos: impl IntoIterator<Item = &'a Punto>) -> Option<Caja> {
        puntos.into_iter().fold(None, |acc, p| {
            let c = Caja {
                xmin: p.x,
                ymin: p.y,
                xmax: p.x,
                ymax: p.y,
            };
            Some(acc.map_or(c, |a: Caja| a.union(&c)))
        })
    }
}

/// Polilínea. Si `cerrado`, el último punto se une con el primero (que no se
/// repite al final).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Subtrazado {
    pub puntos: Vec<Punto>,
    /// Cerrado en el archivo (`h`, `re`, `s`, `b`, `b*`, o termina donde empezó).
    /// Los rellenos y recortes cierran además todo subtrazado de forma implícita.
    pub cerrado: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Regla {
    NoCero,
    ParImpar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "clase")]
pub enum Tipo {
    /// Trazado pintado; `operador` es `S s f F f* B B* b b*`.
    Trazado { operador: &'static str },
    /// Recorte (`W`, `W*`). No pinta.
    Clip { regla: Regla },
    /// Imagen XObject o en línea.
    Imagen,
    /// `sh`: llena el recorte vigente.
    Sombreado,
    /// Solo se registra el origen.
    Texto,
    /// Form XObject. Sus objetos vienen a continuación y lo señalan en `padre`.
    Form,
}

impl Tipo {
    pub fn rellena(&self) -> Option<Regla> {
        match self {
            Tipo::Trazado { operador } => match *operador {
                "f" | "F" | "B" | "b" => Some(Regla::NoCero),
                "f*" | "B*" | "b*" => Some(Regla::ParImpar),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn traza(&self) -> bool {
        matches!(
            self,
            Tipo::Trazado {
                operador: "S" | "s" | "B" | "B*" | "b" | "b*"
            }
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Objeto {
    pub tipo: Tipo,
    /// Trazado o recorte; en imagen y Form, el cuadrilátero transformado.
    /// Vacío en texto y sombreado.
    pub subtrazados: Vec<Subtrazado>,
    /// Caja de la geometría (sin el grosor del trazo). En texto, el origen; en
    /// sombreado, la caja del recorte vigente (`None` si no hay recorte).
    pub caja: Option<Caja>,
    /// Grosor de línea en mm; 0 si no se traza.
    pub grosor: f64,
    /// Índice del recorte vigente (un `Clip`). La cadena completa se obtiene
    /// siguiendo el `clip` de cada recorte.
    pub clip: Option<usize>,
    /// Índice del `Form` que lo contiene; su cuadrilátero también recorta.
    pub padre: Option<usize>,
    /// Posición del operador en el contenido de la página. Dentro de un Form es
    /// la del `Do` de primer nivel.
    pub operador_pagina: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Pagina {
    /// MediaBox en mm.
    pub mediabox: Caja,
    /// `/UserUnit` de la página (1 si no tiene): una unidad del espacio de
    /// usuario mide `unidad` puntos.
    pub unidad: f64,
    pub objetos: Vec<Objeto>,
    pub advertencias: Vec<String>,
}

#[derive(Debug)]
pub enum ErrorPdf {
    Lectura(lopdf::Error),
    SinPaginas,
}

impl fmt::Display for ErrorPdf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorPdf::Lectura(e) => write!(f, "no se pudo leer el PDF: {e}"),
            ErrorPdf::SinPaginas => write!(f, "el PDF no tiene páginas"),
        }
    }
}

impl std::error::Error for ErrorPdf {}

impl From<lopdf::Error> for ErrorPdf {
    fn from(e: lopdf::Error) -> Self {
        ErrorPdf::Lectura(e)
    }
}

/// Abre el PDF e interpreta la página 1.
pub fn leer_pdf(ruta: &Path) -> Result<Pagina, ErrorPdf> {
    leer_documento(&Document::load(ruta)?)
}

/// Interpreta la página 1 de un documento ya cargado.
pub fn leer_documento(doc: &Document) -> Result<Pagina, ErrorPdf> {
    let id = pagina_principal(doc)?;
    let unidad = unidad_de_usuario(doc, id);
    let escala = MM_POR_PUNTO * unidad;

    let mut interprete = Interprete::nuevo(doc);
    let mediabox = heredado(doc, id, b"MediaBox")
        .and_then(|o| numeros::<4>(doc, o))
        .map(|[a, b, c, d]| Caja {
            xmin: a.min(c) * escala,
            ymin: b.min(d) * escala,
            xmax: a.max(c) * escala,
            ymax: b.max(d) * escala,
        })
        .unwrap_or_default();

    let vacio = Dictionary::new();
    let recursos = heredado(doc, id, b"Resources")
        .and_then(|o| o.as_dict().ok())
        .unwrap_or(&vacio);

    let (contenido, avisos) = contenido_pagina(doc, id);
    for a in avisos {
        interprete.avisar(a);
    }

    interprete.ejecutar(&contenido, recursos, Estado::inicial(escala), None, None);
    Ok(Pagina {
        mediabox,
        unidad,
        objetos: interprete.objetos,
        advertencias: interprete.advertencias,
    })
}

/// La página que se analiza (la primera).
pub fn pagina_principal(doc: &Document) -> Result<ObjectId, ErrorPdf> {
    doc.page_iter().next().ok_or(ErrorPdf::SinPaginas)
}

/// `/UserUnit` de la página, o 1.
pub fn unidad_de_usuario(doc: &Document, pagina: ObjectId) -> f64 {
    heredado(doc, pagina, b"UserUnit")
        .and_then(numero)
        .filter(|u| *u > 0.0)
        .unwrap_or(1.0)
}

/// Contenido de la página ya descomprimido. Varios streams de /Contents se
/// leen como uno solo, separados por un salto de línea. Devuelve también lo
/// que no se pudo leer.
pub fn contenido_pagina(doc: &Document, pagina: ObjectId) -> (Vec<u8>, Vec<&'static str>) {
    let mut contenido = Vec::new();
    let mut avisos = Vec::new();
    for parte in doc.get_page_contents(pagina) {
        match doc.get_object(parte).and_then(Object::as_stream) {
            Ok(s) => match descomprimir(s) {
                Some(b) => {
                    contenido.extend_from_slice(&b);
                    contenido.push(b'\n');
                }
                None => avisos.push("no se pudo descomprimir el contenido de la página"),
            },
            Err(_) => avisos.push("falta un stream de contenido de la página"),
        }
    }
    (contenido, avisos)
}

/// Operaciones de un content stream, igual que las recorre el intérprete. El
/// booleano es `false` si hubo basura y se cortó la lectura.
pub fn operaciones(contenido: &[u8]) -> (Vec<lopdf::content::Operation>, bool) {
    match Content::decode_strict(contenido) {
        Ok(c) => (c.operations, true),
        Err(_) => (
            Content::decode_iter(contenido).map_while(Result::ok).collect(),
            false,
        ),
    }
}

/// Atributo de la página, buscando hacia arriba en el árbol de páginas.
pub fn heredado<'a>(doc: &'a Document, mut id: ObjectId, clave: &[u8]) -> Option<&'a Object> {
    for _ in 0..64 {
        let dic = doc.get_dictionary(id).ok()?;
        if let Ok(o) = dic.get(clave) {
            return doc.dereference(o).ok().map(|(_, o)| o);
        }
        id = dic.get(b"Parent").and_then(Object::as_reference).ok()?;
    }
    None
}

fn numero(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(f64::from(*r)),
        _ => None,
    }
}

fn numeros<const N: usize>(doc: &Document, o: &Object) -> Option<[f64; N]> {
    let arreglo = doc.dereference(o).ok()?.1.as_array().ok()?;
    let mut r = [0.0; N];
    if arreglo.len() < N {
        return None;
    }
    for (d, o) in r.iter_mut().zip(arreglo) {
        *d = numero(doc.dereference(o).ok()?.1)?;
    }
    Some(r)
}

/// Los últimos N operandos, si son todos números.
fn operandos<const N: usize>(ops: &[Object]) -> Option<[f64; N]> {
    let cola = &ops[ops.len().checked_sub(N)?..];
    let mut r = [0.0; N];
    for (d, o) in r.iter_mut().zip(cola) {
        *d = numero(o)?;
    }
    Some(r)
}

fn descomprimir(s: &Stream) -> Option<Vec<u8>> {
    if s.dict.has(b"Filter") {
        s.decompressed_content_with_limit(MAX_DESCOMPRIMIDO).ok()
    } else {
        Some(s.content.clone())
    }
}

/// Matriz PDF `[a b c d e f]`.
#[derive(Clone, Copy)]
struct Matriz([f64; 6]);

impl Matriz {
    const IDENTIDAD: Matriz = Matriz([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// Aplica `self` y después `otra`.
    fn luego(self, otra: Matriz) -> Matriz {
        let (a, b) = (self.0, otra.0);
        Matriz([
            a[0] * b[0] + a[1] * b[2],
            a[0] * b[1] + a[1] * b[3],
            a[2] * b[0] + a[3] * b[2],
            a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4],
            a[4] * b[1] + a[5] * b[3] + b[5],
        ])
    }

    fn punto(&self, x: f64, y: f64) -> Punto {
        let m = self.0;
        Punto {
            x: m[0] * x + m[2] * y + m[4],
            y: m[1] * x + m[3] * y + m[5],
        }
    }

    fn escala_media(&self) -> f64 {
        let m = self.0;
        (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
    }

    fn rectangulo(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> Subtrazado {
        Subtrazado {
            puntos: vec![
                self.punto(x0, y0),
                self.punto(x1, y0),
                self.punto(x1, y1),
                self.punto(x0, y1),
            ],
            cerrado: true,
        }
    }
}

/// Estado gráfico que guarda `q` y repone `Q`.
#[derive(Clone, Copy)]
struct Estado {
    /// De espacio de usuario actual a mm de página.
    ctm: Matriz,
    grosor: f64,
    clip: Option<usize>,
    /// Intersección de las cajas de recortes y Forms; `None` = sin recorte.
    recorte: Option<Option<Caja>>,
    interlineado: f64,
}

impl Estado {
    fn inicial(escala: f64) -> Estado {
        Estado {
            ctm: Matriz([escala, 0.0, 0.0, escala, 0.0, 0.0]),
            grosor: 1.0,
            clip: None,
            recorte: None,
            interlineado: 0.0,
        }
    }

    fn recortar(&mut self, caja: Option<Caja>) {
        self.recorte = Some(match (self.recorte, caja) {
            (None, c) => c,
            (Some(Some(a)), Some(b)) => a.interseccion(&b),
            _ => None,
        });
    }
}

/// Trazado en construcción, ya en coordenadas de página.
#[derive(Default)]
struct Trazado {
    subtrazados: Vec<Subtrazado>,
    actual: Vec<Punto>,
    /// Punto corriente.
    cursor: Option<Punto>,
}

impl Trazado {
    fn mover(&mut self, p: Punto) {
        self.terminar(false);
        self.actual.push(p);
        self.cursor = Some(p);
    }

    fn linea(&mut self, p: Punto) {
        let Some(c) = self.cursor else { return };
        // Tras `h` o `re` se puede seguir sin `m`.
        if self.actual.is_empty() {
            self.actual.push(c);
        }
        self.actual.push(p);
        self.cursor = Some(p);
    }

    fn curva(&mut self, p1: Punto, p2: Punto, p3: Punto) {
        let Some(p0) = self.cursor else { return };
        // Cota de Wang: cantidad de tramos para no pasar la tolerancia.
        let d2 = |a: Punto, b: Punto, c: Punto| (a.x - 2.0 * b.x + c.x).hypot(a.y - 2.0 * b.y + c.y);
        let d = d2(p0, p1, p2).max(d2(p1, p2, p3));
        let n = (0.75 * d / TOLERANCIA_MM).sqrt().ceil().clamp(1.0, 4096.0) as u32;
        for i in 1..n {
            let t = f64::from(i) / f64::from(n);
            let u = 1.0 - t;
            let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.linea(Punto {
                x: a * p0.x + b * p1.x + c * p2.x + e * p3.x,
                y: a * p0.y + b * p1.y + c * p2.y + e * p3.y,
            });
        }
        self.linea(p3);
    }

    fn cerrar(&mut self) {
        let inicio = self.actual.first().copied();
        self.terminar(true);
        if inicio.is_some() {
            self.cursor = inicio;
        }
    }

    fn terminar(&mut self, cerrar: bool) {
        let mut puntos = std::mem::take(&mut self.actual);
        // Un `m` suelto no dibuja nada.
        if puntos.len() < 2 {
            return;
        }
        let (a, b) = (puntos[0], puntos[puntos.len() - 1]);
        let vuelve = puntos.len() > 2 && (a.x - b.x).hypot(a.y - b.y) < 0.01;
        if vuelve {
            puntos.pop();
        }
        self.subtrazados.push(Subtrazado {
            puntos,
            cerrado: cerrar || vuelve,
        });
    }
}

struct Interprete<'a> {
    doc: &'a Document,
    objetos: Vec<Objeto>,
    advertencias: Vec<String>,
    /// Forms abiertos, para cortar ciclos.
    abiertos: Vec<ObjectId>,
    contenidos: HashMap<ObjectId, Rc<Vec<u8>>>,
    operadores: usize,
}

impl<'a> Interprete<'a> {
    fn nuevo(doc: &'a Document) -> Self {
        Interprete {
            doc,
            objetos: Vec::new(),
            advertencias: Vec::new(),
            abiertos: Vec::new(),
            contenidos: HashMap::new(),
            operadores: 0,
        }
    }

    fn avisar(&mut self, texto: &str) {
        if self.advertencias.len() < MAX_ADVERTENCIAS
            && !self.advertencias.iter().any(|a| a == texto)
        {
            self.advertencias.push(texto.to_owned());
        }
    }

    fn lleno(&mut self) -> bool {
        let lleno = self.operadores >= MAX_OPERADORES || self.objetos.len() >= MAX_OBJETOS;
        if lleno {
            self.avisar("contenido demasiado grande: se cortó la lectura");
        }
        lleno
    }

    /// Busca `recursos[categoria][nombre]`.
    fn recurso(
        &self,
        recursos: &'a Dictionary,
        categoria: &[u8],
        nombre: &[u8],
    ) -> Option<(Option<ObjectId>, &'a Object)> {
        let (_, grupo) = self.doc.dereference(recursos.get(categoria).ok()?).ok()?;
        self.doc.dereference(grupo.as_dict().ok()?.get(nombre).ok()?).ok()
    }

    fn agregar(
        &mut self,
        tipo: Tipo,
        subtrazados: Vec<Subtrazado>,
        estado: &Estado,
        padre: Option<usize>,
        operador_pagina: usize,
    ) -> usize {
        let caja = Caja::de_puntos(subtrazados.iter().flat_map(|s| &s.puntos));
        let grosor = if tipo.traza() {
            estado.grosor * estado.ctm.escala_media()
        } else {
            0.0
        };
        self.objetos.push(Objeto {
            tipo,
            subtrazados,
            caja,
            grosor,
            clip: estado.clip,
            padre,
            operador_pagina,
        });
        self.objetos.len() - 1
    }

    /// Ejecuta un content stream. `origen` es el operador de página del `Do`
    /// que nos trajo, si estamos dentro de un Form.
    fn ejecutar(
        &mut self,
        contenido: &[u8],
        recursos: &'a Dictionary,
        mut estado: Estado,
        padre: Option<usize>,
        origen: Option<usize>,
    ) {
        let mut pila: Vec<Estado> = Vec::new();
        let mut trazado = Trazado::default();
        let mut recorte_pendiente: Option<Regla> = None;
        // Matriz de línea de texto (dentro de BT/ET).
        let mut texto = Matriz::IDENTIDAD;

        // La lectura estricta detecta basura que la otra saltea en silencio.
        let (operaciones, completas) = operaciones(contenido);
        if !completas {
            self.avisar("contenido ilegible: se ignoró el resto de un stream");
        }

        for (indice, operacion) in operaciones.into_iter().enumerate() {
            if self.lleno() {
                break;
            }
            self.operadores += 1;
            let en_pagina = origen.unwrap_or(indice);
            let a = &operacion.operands[..];
            let op = operacion.operator.as_str();
            match op {
                "q" => pila.push(estado),
                "Q" => {
                    if let Some(e) = pila.pop() {
                        estado = e;
                    }
                }
                "cm" => {
                    if let Some(m) = operandos::<6>(a) {
                        estado.ctm = Matriz(m).luego(estado.ctm);
                    }
                }
                "w" => {
                    if let Some([g]) = operandos(a) {
                        estado.grosor = g;
                    }
                }
                "gs" => {
                    let grosor = a
                        .last()
                        .and_then(|n| n.as_name().ok())
                        .and_then(|n| self.recurso(recursos, b"ExtGState", n))
                        .and_then(|(_, o)| o.as_dict().ok()?.get(b"LW").ok())
                        .and_then(numero);
                    if let Some(g) = grosor {
                        estado.grosor = g;
                    }
                }

                "m" => {
                    if let Some([x, y]) = operandos(a) {
                        trazado.mover(estado.ctm.punto(x, y));
                    }
                }
                "l" => {
                    if let Some([x, y]) = operandos(a) {
                        trazado.linea(estado.ctm.punto(x, y));
                    }
                }
                "c" => {
                    if let Some([x1, y1, x2, y2, x3, y3]) = operandos(a) {
                        let m = estado.ctm;
                        trazado.curva(m.punto(x1, y1), m.punto(x2, y2), m.punto(x3, y3));
                    }
                }
                "v" => {
                    if let (Some([x2, y2, x3, y3]), Some(p0)) = (operandos(a), trazado.cursor) {
                        let m = estado.ctm;
                        trazado.curva(p0, m.punto(x2, y2), m.punto(x3, y3));
                    }
                }
                "y" => {
                    if let Some([x1, y1, x3, y3]) = operandos(a) {
                        let m = estado.ctm;
                        let fin = m.punto(x3, y3);
                        trazado.curva(m.punto(x1, y1), fin, fin);
                    }
                }
                "h" => trazado.cerrar(),
                "re" => {
                    if let Some([x, y, w, h]) = operandos(a) {
                        trazado.terminar(false);
                        let r = estado.ctm.rectangulo(x, y, x + w, y + h);
                        trazado.cursor = Some(r.puntos[0]);
                        trazado.subtrazados.push(r);
                    }
                }

                "W" => recorte_pendiente = Some(Regla::NoCero),
                "W*" => recorte_pendiente = Some(Regla::ParImpar),
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                    let operador = match op {
                        "S" => "S",
                        "s" => "s",
                        "f" => "f",
                        "F" => "F",
                        "f*" => "f*",
                        "B" => "B",
                        "B*" => "B*",
                        "b" => "b",
                        "b*" => "b*",
                        _ => "n",
                    };
                    if matches!(operador, "s" | "b" | "b*") {
                        trazado.cerrar();
                    } else {
                        trazado.terminar(false);
                    }
                    let subtrazados = std::mem::take(&mut trazado).subtrazados;
                    let recorte = recorte_pendiente.take();
                    if subtrazados.is_empty() {
                        // Un recorte con trazado vacío no deja ver nada.
                        if recorte.is_some() {
                            estado.recortar(None);
                        }
                        continue;
                    }
                    let copia = recorte.map(|r| (r, subtrazados.clone()));
                    // El recorte nuevo rige después de pintar.
                    if operador != "n" {
                        let tipo = Tipo::Trazado { operador };
                        self.agregar(tipo, subtrazados, &estado, padre, en_pagina);
                    }
                    if let Some((regla, subtrazados)) = copia {
                        let tipo = Tipo::Clip { regla };
                        let i = self.agregar(tipo, subtrazados, &estado, padre, en_pagina);
                        estado.clip = Some(i);
                        estado.recortar(self.objetos[i].caja);
                    }
                }

                "sh" => {
                    let i = self.agregar(Tipo::Sombreado, Vec::new(), &estado, padre, en_pagina);
                    self.objetos[i].caja = estado.recorte.flatten();
                }

                "BT" => texto = Matriz::IDENTIDAD,
                "Tm" => {
                    if let Some(m) = operandos::<6>(a) {
                        texto = Matriz(m);
                    }
                }
                "Td" | "TD" => {
                    if let Some([x, y]) = operandos(a) {
                        if op == "TD" {
                            estado.interlineado = -y;
                        }
                        texto = Matriz([1.0, 0.0, 0.0, 1.0, x, y]).luego(texto);
                    }
                }
                "TL" => {
                    if let Some([l]) = operandos(a) {
                        estado.interlineado = l;
                    }
                }
                "T*" | "Tj" | "TJ" | "'" | "\"" => {
                    if matches!(op, "T*" | "'" | "\"") {
                        let salto = Matriz([1.0, 0.0, 0.0, 1.0, 0.0, -estado.interlineado]);
                        texto = salto.luego(texto);
                    }
                    if op != "T*" {
                        let origen_texto = texto.luego(estado.ctm).punto(0.0, 0.0);
                        let i = self.agregar(Tipo::Texto, Vec::new(), &estado, padre, en_pagina);
                        self.objetos[i].caja = Caja::de_puntos([&origen_texto]);
                    }
                }

                // Imagen en línea: ocupa el cuadrado unidad.
                "BI" => {
                    let cuadro = estado.ctm.rectangulo(0.0, 0.0, 1.0, 1.0);
                    self.agregar(Tipo::Imagen, vec![cuadro], &estado, padre, en_pagina);
                }
                "Do" => {
                    if let Some(nombre) = a.last().and_then(|n| n.as_name().ok()) {
                        self.hacer(nombre, recursos, estado, padre, en_pagina);
                    }
                }
                // Colores, contenido marcado y operadores desconocidos.
                _ => {}
            }
        }
    }

    /// Operador `Do`.
    fn hacer(
        &mut self,
        nombre: &[u8],
        recursos: &'a Dictionary,
        mut estado: Estado,
        padre: Option<usize>,
        en_pagina: usize,
    ) {
        let Some((id, Object::Stream(s))) = self.recurso(recursos, b"XObject", nombre) else {
            self.avisar("`Do` de un XObject que no está en los recursos");
            return;
        };
        match s.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                let cuadro = estado.ctm.rectangulo(0.0, 0.0, 1.0, 1.0);
                self.agregar(Tipo::Imagen, vec![cuadro], &estado, padre, en_pagina);
            }
            Ok(b"Form") => {
                if let Some(m) = s.dict.get(b"Matrix").ok().and_then(|o| numeros::<6>(self.doc, o)) {
                    estado.ctm = Matriz(m).luego(estado.ctm);
                }
                let bbox = s.dict.get(b"BBox").ok().and_then(|o| numeros::<4>(self.doc, o));
                let cuadro = bbox.map(|[a, b, c, d]| estado.ctm.rectangulo(a, b, c, d));
                if cuadro.is_none() {
                    self.avisar("Form sin /BBox");
                }
                let cuadro: Vec<_> = cuadro.into_iter().collect();
                let i = self.agregar(Tipo::Form, cuadro, &estado, padre, en_pagina);
                if let Some(caja) = self.objetos[i].caja {
                    estado.recortar(Some(caja));
                }

                if self.abiertos.len() >= MAX_PROFUNDIDAD_FORM
                    || id.is_some_and(|id| self.abiertos.contains(&id))
                {
                    self.avisar("Form recursivo o demasiado anidado");
                    return;
                }
                let contenido = match id.and_then(|id| self.contenidos.get(&id).cloned()) {
                    Some(c) => c,
                    None => {
                        let Some(c) = descomprimir(s).map(Rc::new) else {
                            self.avisar("no se pudo descomprimir un Form");
                            return;
                        };
                        if let Some(id) = id {
                            self.contenidos.insert(id, c.clone());
                        }
                        c
                    }
                };
                // Un Form sin recursos propios usa los de quien lo llama.
                let propios = s
                    .dict
                    .get(b"Resources")
                    .ok()
                    .and_then(|o| self.doc.dereference(o).ok())
                    .and_then(|(_, o)| o.as_dict().ok());
                // Un Form directo (sin id) no existe en un PDF válido.
                let id = id.unwrap_or_default();
                self.abiertos.push(id);
                self.ejecutar(
                    &contenido,
                    propios.unwrap_or(recursos),
                    estado,
                    Some(i),
                    Some(en_pagina),
                );
                self.abiertos.pop();
            }
            _ => self.avisar("XObject de tipo desconocido"),
        }
    }
}
