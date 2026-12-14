//! Comparación visual entre el PDF original y el de salida (PLAN.md §4,
//! verificación 2). Va en un crate aparte para que `dqz_motor` no dependa de
//! pdfium. La biblioteca se carga en tiempo de ejecución desde una ruta.
//!
//! Por cada pieza se renderiza la caja de su contorno en el original, y la
//! misma grilla de píxeles en la salida (la matriz de render de la salida
//! lleva la inversa de la transformación de la pieza). Se comparan los
//! píxeles de adentro del contorno, sin una franja de borde. El trazo del
//! contorno (la línea de corte) cae en esa franja: de él se ocupa la
//! verificación estructural, no esta.

use std::ffi::{c_int, c_void};
use std::path::Path;

use dqz_motor::geom::{self, Matriz};
use dqz_motor::pdf_in::{MM_POR_PUNTO, Punto};
use dqz_motor::verificar_salida::{Comparables, PiezaComparable};
use pdfium_render::prelude::*;

/// `FPDFBitmap_BGRx`.
const BGRX: c_int = 3;

#[derive(Clone, Copy, Debug)]
pub struct Opciones {
    pub dpi: f64,
    /// Franja de borde que no se compara, en mm.
    pub borde_mm: f64,
    /// Un píxel es distinto si algún canal difiere más que esto (0 a 255).
    pub tolerancia: u8,
    /// Fracción máxima de píxeles distintos por pieza.
    pub umbral: f64,
}

impl Default for Opciones {
    fn default() -> Self {
        Opciones { dpi: 40.0, borde_mm: 1.0, tolerancia: 16, umbral: 0.005 }
    }
}

/// Imagen RGB.
#[derive(Clone)]
pub struct Imagen {
    pub ancho: usize,
    pub alto: usize,
    pub rgb: Vec<u8>,
}

impl Imagen {
    pub fn guardar(&self, ruta: &Path) -> Result<(), String> {
        let archivo = std::fs::File::create(ruta).map_err(|e| e.to_string())?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(archivo), self.ancho as u32, self.alto as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.rgb).map_err(|e| e.to_string())
    }
}

/// pdfium cargado.
pub struct Pdfium {
    b: Box<dyn PdfiumLibraryBindings>,
}

impl Pdfium {
    pub fn cargar(dll: &Path) -> Result<Self, String> {
        let b = pdfium_render::prelude::Pdfium::bind_to_library(dll)
            .map_err(|e| format!("no se pudo cargar pdfium: {e:?}"))?;
        // Una sola vez: `bind_to_library` falla si ya hay otra instancia.
        unsafe { b.FPDF_InitLibrary() };
        Ok(Pdfium { b })
    }

    /// Abre la primera página de un PDF en memoria.
    pub fn abrir(&self, datos: Vec<u8>) -> Result<Pagina<'_>, String> {
        unsafe {
            let doc = self.b.FPDF_LoadMemDocument64(&datos, None);
            if doc.is_null() {
                return Err("pdfium no pudo abrir el PDF".into());
            }
            let pagina = self.b.FPDF_LoadPage(doc, 0);
            if pagina.is_null() {
                self.b.FPDF_CloseDocument(doc);
                return Err("pdfium no pudo abrir la página".into());
            }
            let mut p = Pagina { pdfium: self, doc, pagina, _datos: datos, caja: [0.0; 4], escala: 1.0 };
            if self.b.FPDFPage_GetRotation(pagina) != 0 {
                return Err("la página está girada (/Rotate): no está contemplado".into());
            }
            let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
            if self.b.FPDF_GetPageBoundingBox(pagina, &mut r) == 0 || r.right <= r.left {
                return Err("pdfium no dio la caja de la página".into());
            }
            p.caja = [r.left as f64, r.bottom as f64, r.right as f64, r.top as f64];
            p.escala = self.b.FPDF_GetPageWidthF(pagina) as f64 / (p.caja[2] - p.caja[0]);
            Ok(p)
        }
    }
}

pub struct Pagina<'a> {
    pdfium: &'a Pdfium,
    doc: FPDF_DOCUMENT,
    pagina: FPDF_PAGE,
    _datos: Vec<u8>,
    /// Caja visible en unidades de usuario: `[izq, abajo, der, arriba]`.
    caja: [f64; 4],
    /// Puntos de pdfium por unidad de usuario.
    escala: f64,
}

impl Drop for Pagina<'_> {
    fn drop(&mut self) {
        unsafe {
            self.pdfium.b.FPDF_ClosePage(self.pagina);
            self.pdfium.b.FPDF_CloseDocument(self.doc);
        }
    }
}

impl Pagina<'_> {
    /// Renderiza sobre blanco una imagen de `ancho` x `alto` píxeles. `m`
    /// lleva unidades de usuario de la página a píxeles (`y` hacia abajo).
    /// También dibuja lo que queda fuera de la página.
    pub fn renderizar(&self, m: Matriz, ancho: usize, alto: usize) -> Result<Imagen, String> {
        if ancho == 0 || alto == 0 || ancho * alto > 40_000_000 {
            return Err(format!("tamaño de imagen inválido: {ancho} x {alto}"));
        }
        // pdfium parte de puntos con el origen arriba a la izquierda de la
        // caja de la página.
        let s = 1.0 / self.escala;
        let a_usuario: Matriz = [s, 0.0, 0.0, -s, self.caja[0], self.caja[3]];
        // Sin ruido en los términos que deben ser cero (los giros rectos).
        let v = geom::luego(a_usuario, m).map(|x| if x.abs() < 1e-9 { 0.0 } else { x as f32 });
        let matriz = FS_MATRIX { a: v[0], b: v[1], c: v[2], d: v[3], e: v[4], f: v[5] };
        let recorte = FS_RECTF { left: 0.0, top: 0.0, right: ancho as f32, bottom: alto as f32 };
        let mut bgrx = vec![255u8; ancho * alto * 4];
        unsafe {
            let b = &self.pdfium.b;
            let mapa = b.FPDFBitmap_CreateEx(
                ancho as c_int,
                alto as c_int,
                BGRX,
                bgrx.as_mut_ptr() as *mut c_void,
                (ancho * 4) as c_int,
            );
            if mapa.is_null() {
                return Err("pdfium no pudo crear la imagen".into());
            }
            b.FPDF_RenderPageBitmapWithMatrix(mapa, self.pagina, &matriz, &recorte, 0);
            b.FPDFBitmap_Destroy(mapa);
        }
        let rgb = bgrx.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        Ok(Imagen { ancho, alto, rgb })
    }

    /// La página entera con el ancho pedido en píxeles.
    pub fn vista(&self, ancho: usize) -> Result<Imagen, String> {
        let [x0, y0, x1, y1] = self.caja;
        let k = ancho as f64 / (x1 - x0);
        let alto = ((y1 - y0) * k).ceil() as usize;
        self.renderizar([k, 0.0, 0.0, -k, -x0 * k, y1 * k], ancho, alto)
    }
}

fn inversa(m: Matriz) -> Matriz {
    let d = geom::determinante(&m);
    let [a, b, c, e_, tx, ty] = m;
    [e_ / d, -b / d, -c / d, a / d, (c * ty - e_ * tx) / d, (b * tx - a * ty) / d]
}

/// Píxeles que se comparan: adentro del contorno (en píxeles) y a más de
/// `borde` píxeles de él.
fn mascara(pol: &[Punto], ancho: usize, alto: usize, borde: f64) -> Vec<bool> {
    let mut m = vec![false; ancho * alto];
    let n = pol.len();
    let mut cortes = Vec::new();
    for y in 0..alto {
        let yc = y as f64 + 0.5;
        cortes.clear();
        for i in 0..n {
            let (a, b) = (pol[i], pol[(i + 1) % n]);
            if (a.y > yc) != (b.y > yc) {
                cortes.push(a.x + (yc - a.y) * (b.x - a.x) / (b.y - a.y));
            }
        }
        cortes.sort_by(f64::total_cmp);
        for par in cortes.chunks_exact(2) {
            let x0 = (par[0] - 0.5).ceil().max(0.0) as usize;
            let x1 = ((par[1] - 0.5).floor() + 1.0).clamp(0.0, ancho as f64) as usize;
            for x in x0..x1 {
                m[y * ancho + x] = true;
            }
        }
    }
    for i in 0..n {
        let (a, b) = (pol[i], pol[(i + 1) % n]);
        let desde = |v: f64| (v - borde - 1.0).floor().max(0.0) as usize;
        let hasta = |v: f64, max: usize| ((v + borde + 1.0).ceil().max(0.0) as usize).min(max);
        for y in desde(a.y.min(b.y))..hasta(a.y.max(b.y), alto) {
            for x in desde(a.x.min(b.x))..hasta(a.x.max(b.x), ancho) {
                let p = Punto { x: x as f64 + 0.5, y: y as f64 + 0.5 };
                if geom::distancia_segmento(p, a, b) <= borde {
                    m[y * ancho + x] = false;
                }
            }
        }
    }
    m
}

#[derive(Clone, Debug)]
pub struct ResultadoPieza {
    pub pieza: usize,
    /// Píxeles comparados.
    pub pixeles: usize,
    /// Píxeles que difieren más que la tolerancia.
    pub distintos: usize,
    /// Píxeles con cualquier diferencia.
    pub con_diferencia: usize,
    /// Píxeles no blancos en el original y en la salida.
    pub contenido_original: usize,
    pub contenido_salida: usize,
    pub ok: bool,
}

impl ResultadoPieza {
    pub fn fraccion(&self, n: usize) -> f64 {
        n as f64 / self.pixeles.max(1) as f64
    }
}

/// Las dos vistas de una pieza, en la orientación del original.
pub struct Vistas {
    pub original: Imagen,
    pub salida: Imagen,
    mascara: Vec<bool>,
    tolerancia: u8,
}

impl Vistas {
    /// El original en gris claro, con lo distinto en rojo y lo que no se
    /// compara en celeste.
    pub fn diferencia(&self) -> Imagen {
        let mut d = self.original.clone();
        for (i, p) in d.rgb.chunks_exact_mut(3).enumerate() {
            let q = &self.salida.rgb[i * 3..i * 3 + 3];
            let dif = p.iter().zip(q).any(|(a, b)| a.abs_diff(*b) > self.tolerancia);
            let gris = ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 6 + 128) as u8;
            let c = match (self.mascara[i], dif) {
                (true, true) => [230, 0, 0],
                (true, false) => [gris; 3],
                (false, _) => [200, 225, 240],
            };
            p.copy_from_slice(&c);
        }
        d
    }
}

/// Compara una pieza.
pub fn comparar_pieza(
    original: &Pagina,
    salida: &Pagina,
    c: &Comparables,
    pieza: &PiezaComparable,
    op: &Opciones,
) -> Result<(ResultadoPieza, Vistas), String> {
    let ppm = op.dpi / 25.4;
    let caja = geom::caja(&pieza.contorno);
    let ancho = (caja.ancho() * ppm).ceil() as usize;
    let alto = (caja.alto() * ppm).ceil() as usize;
    // De mm del original a píxeles.
    let a_px: Matriz = [ppm, 0.0, 0.0, -ppm, -caja.xmin * ppm, caja.ymax * ppm];
    let k = |unidad: f64| {
        let k = MM_POR_PUNTO * unidad;
        [k, 0.0, 0.0, k, 0.0, 0.0]
    };
    let vista_o = original.renderizar(geom::luego(k(c.unidad_original), a_px), ancho, alto)?;
    let m_salida = geom::luego(geom::luego(k(c.unidad_salida), inversa(pieza.matriz)), a_px);
    let vista_s = salida.renderizar(m_salida, ancho, alto)?;
    let mascara = mascara(&geom::transformar(&a_px, &pieza.contorno), ancho, alto, op.borde_mm * ppm);

    let mut r = ResultadoPieza {
        pieza: pieza.pieza,
        pixeles: 0,
        distintos: 0,
        con_diferencia: 0,
        contenido_original: 0,
        contenido_salida: 0,
        ok: false,
    };
    let no_blanco = |p: &[u8]| p.iter().any(|&v| v < 250);
    for ((p, q), _) in vista_o
        .rgb
        .chunks_exact(3)
        .zip(vista_s.rgb.chunks_exact(3))
        .zip(&mascara)
        .filter(|(_, m)| **m)
    {
        r.pixeles += 1;
        let dif = p.iter().zip(q).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        r.con_diferencia += usize::from(dif > 0);
        r.distintos += usize::from(dif > op.tolerancia);
        r.contenido_original += usize::from(no_blanco(p));
        r.contenido_salida += usize::from(no_blanco(q));
    }
    // Dos vistas en blanco no prueban nada.
    r.ok = r.pixeles > 0 && r.contenido_original > 0 && r.fraccion(r.distintos) < op.umbral;
    Ok((r, Vistas { original: vista_o, salida: vista_s, mascara, tolerancia: op.tolerancia }))
}

/// Compara todas las piezas. `con_falla` recibe las vistas de cada pieza que
/// no pasa.
pub fn comparar(
    original: &Pagina,
    salida: &Pagina,
    c: &Comparables,
    op: &Opciones,
    mut con_falla: impl FnMut(usize, &Vistas) -> Result<(), String>,
) -> Result<Vec<ResultadoPieza>, String> {
    if c.piezas.is_empty() {
        return Err("no hay piezas para comparar".into());
    }
    let mut res = Vec::with_capacity(c.piezas.len());
    for (i, p) in c.piezas.iter().enumerate() {
        let (r, v) = comparar_pieza(original, salida, c, p, op)?;
        if !r.ok {
            con_falla(i, &v)?;
        }
        res.push(r);
    }
    Ok(res)
}
