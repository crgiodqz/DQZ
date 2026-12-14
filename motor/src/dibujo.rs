//! Dibujo del acomodo en PNG (rasterizado propio, sin antialias).

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use crate::geom;
use crate::pdf_in::Punto;

pub struct Lienzo {
    ancho: usize,
    alto: usize,
    px: Vec<u8>,
}

type Color = [u8; 3];

impl Lienzo {
    pub fn new(ancho: usize, alto: usize, fondo: Color) -> Self {
        let mut px = Vec::with_capacity(ancho * alto * 3);
        for _ in 0..ancho * alto {
            px.extend_from_slice(&fondo);
        }
        Lienzo { ancho, alto, px }
    }

    fn poner(&mut self, x: i64, y: i64, c: Color) {
        if x >= 0 && y >= 0 && (x as usize) < self.ancho && (y as usize) < self.alto {
            let i = (y as usize * self.ancho + x as usize) * 3;
            self.px[i..i + 3].copy_from_slice(&c);
        }
    }

    /// Relleno par-impar por líneas de barrido (coordenadas en píxeles).
    pub fn rellenar(&mut self, pol: &[(f64, f64)], c: Color) {
        let n = pol.len();
        if n < 3 {
            return;
        }
        let ymin = pol.iter().map(|p| p.1).fold(f64::INFINITY, f64::min).floor().max(0.0) as usize;
        let ymax = (pol.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max).ceil() as usize)
            .min(self.alto.saturating_sub(1));
        let mut cortes = Vec::new();
        for y in ymin..=ymax {
            let yc = y as f64 + 0.5;
            cortes.clear();
            for i in 0..n {
                let (a, b) = (pol[i], pol[(i + 1) % n]);
                if (a.1 > yc) != (b.1 > yc) {
                    cortes.push(a.0 + (yc - a.1) * (b.0 - a.0) / (b.1 - a.1));
                }
            }
            cortes.sort_by(f64::total_cmp);
            for par in cortes.chunks_exact(2) {
                let x0 = (par[0] - 0.5).ceil().max(0.0) as i64;
                let x1 = (par[1] - 0.5).floor() as i64;
                for x in x0..=x1 {
                    self.poner(x, y as i64, c);
                }
            }
        }
    }

    pub fn linea(&mut self, a: (f64, f64), b: (f64, f64), c: Color) {
        let pasos = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0) as usize;
        for k in 0..=pasos {
            let t = k as f64 / pasos as f64;
            self.poner(
                (a.0 + (b.0 - a.0) * t).round() as i64,
                (a.1 + (b.1 - a.1) * t).round() as i64,
                c,
            );
        }
    }

    pub fn contorno(&mut self, pol: &[(f64, f64)], c: Color) {
        for i in 0..pol.len() {
            self.linea(pol[i], pol[(i + 1) % pol.len()], c);
        }
    }

    /// Número con una tipografía de 3×5 píxeles agrandada `escala` veces,
    /// centrado en `(x, y)`.
    pub fn numero(&mut self, n: usize, x: f64, y: f64, escala: i64, c: Color) {
        const DIGITOS: [[u8; 5]; 10] = [
            [7, 5, 5, 5, 7],
            [2, 6, 2, 2, 7],
            [7, 1, 7, 4, 7],
            [7, 1, 7, 1, 7],
            [5, 5, 7, 1, 1],
            [7, 4, 7, 1, 7],
            [7, 4, 7, 5, 7],
            [7, 1, 1, 1, 1],
            [7, 5, 7, 5, 7],
            [7, 5, 7, 1, 7],
        ];
        let texto = n.to_string();
        let ancho = (texto.len() as i64 * 4 - 1) * escala;
        let x0 = x.round() as i64 - ancho / 2;
        let y0 = y.round() as i64 - 5 * escala / 2;
        for (k, ch) in texto.bytes().enumerate() {
            let d = DIGITOS[(ch - b'0') as usize];
            for (fila, bits) in d.iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        for dy in 0..escala {
                            for dx in 0..escala {
                                self.poner(
                                    x0 + (k as i64 * 4 + col) * escala + dx,
                                    y0 + fila as i64 * escala + dy,
                                    c,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn guardar(&self, ruta: &Path) -> Result<(), String> {
        let archivo = File::create(ruta).map_err(|e| e.to_string())?;
        let mut enc = png::Encoder::new(BufWriter::new(archivo), self.ancho as u32, self.alto as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.px).map_err(|e| e.to_string())
    }
}

/// Paleta clara para los grupos.
fn color_grupo(g: usize) -> Color {
    const P: [Color; 8] = [
        [198, 219, 239],
        [253, 208, 162],
        [199, 233, 192],
        [218, 218, 235],
        [252, 187, 161],
        [204, 235, 197],
        [254, 230, 206],
        [222, 203, 228],
    ];
    P[g % P.len()]
}

/// Dibuja el pliego (`x` de 0 a `ancho`, `y` de 0 a `largo`, `y = 0` abajo)
/// con cada pieza rellena por grupo, su contorno y su número.
pub fn dibujar_pliego(
    ruta: &Path,
    ancho: f64,
    largo: f64,
    piezas: &[(Vec<Punto>, usize, usize)],
    px_por_mm: f64,
) -> Result<(), String> {
    let margen = 20.0;
    let w = (ancho * px_por_mm + 2.0 * margen).ceil() as usize;
    let h = (largo * px_por_mm + 2.0 * margen).ceil() as usize;
    let mut l = Lienzo::new(w, h, [255, 255, 255]);
    let a_px = |p: &Punto| (margen + p.x * px_por_mm, margen + (largo - p.y) * px_por_mm);
    // Pliego.
    let esquinas = [
        Punto { x: 0.0, y: 0.0 },
        Punto { x: ancho, y: 0.0 },
        Punto { x: ancho, y: largo },
        Punto { x: 0.0, y: largo },
    ];
    let marco: Vec<_> = esquinas.iter().map(a_px).collect();
    l.rellenar(&marco, [245, 245, 240]);
    for (pol, grupo, _) in piezas {
        let p: Vec<_> = pol.iter().map(a_px).collect();
        l.rellenar(&p, color_grupo(*grupo));
    }
    for (pol, _, _) in piezas {
        let p: Vec<_> = pol.iter().map(a_px).collect();
        l.contorno(&p, [20, 40, 140]);
    }
    l.contorno(&marco, [120, 120, 120]);
    let escala = ((px_por_mm * 40.0) / 5.0).round().clamp(1.0, 6.0) as i64;
    for (pol, _, n) in piezas {
        let c = geom::centroide(pol);
        let (x, y) = a_px(&c);
        l.numero(*n, x, y, escala, [0, 0, 0]);
    }
    l.guardar(ruta)
}
