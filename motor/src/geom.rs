//! Geometría plana chica: polígonos como `Vec<Punto>` (cerrados, sin repetir el
//! primer punto) y movimientos rígidos como matrices PDF `[a b c d e f]`.
//! Todo en mm.

use geo::{BooleanOps, Buffer, LineString, Polygon};
use geo::algorithm::buffer::{BufferStyle, LineJoin};

use crate::pdf_in::{Caja, Punto};

/// Matriz `[a b c d e f]`: `x' = a x + c y + e`, `y' = b x + d y + f`.
pub type Matriz = [f64; 6];

pub const IDENTIDAD: Matriz = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Giro en grados (antihorario) alrededor del origen.
pub fn giro(grados: f64) -> Matriz {
    let (s, c) = grados.to_radians().sin_cos();
    [c, s, -s, c, 0.0, 0.0]
}

pub fn traslacion(dx: f64, dy: f64) -> Matriz {
    [1.0, 0.0, 0.0, 1.0, dx, dy]
}

/// Aplica `m` y después `n`.
pub fn luego(m: Matriz, n: Matriz) -> Matriz {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

pub fn aplicar(m: &Matriz, p: Punto) -> Punto {
    Punto {
        x: m[0] * p.x + m[2] * p.y + m[4],
        y: m[1] * p.x + m[3] * p.y + m[5],
    }
}

pub fn transformar(m: &Matriz, pol: &[Punto]) -> Vec<Punto> {
    pol.iter().map(|p| aplicar(m, *p)).collect()
}

pub fn determinante(m: &Matriz) -> f64 {
    m[0] * m[3] - m[1] * m[2]
}

/// Ángulo de giro de una matriz rígida, en grados `[0, 360)`.
pub fn angulo(m: &Matriz) -> f64 {
    m[1].atan2(m[0]).to_degrees().rem_euclid(360.0)
}

/// Área con signo (positiva si es antihorario).
pub fn area_con_signo(pol: &[Punto]) -> f64 {
    let n = pol.len();
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (pol[i], pol[(i + 1) % n]);
        s += a.x * b.y - b.x * a.y;
    }
    s / 2.0
}

pub fn area(pol: &[Punto]) -> f64 {
    area_con_signo(pol).abs()
}

pub fn centroide(pol: &[Punto]) -> Punto {
    let n = pol.len();
    let (mut cx, mut cy, mut a) = (0.0, 0.0, 0.0);
    // Respecto del primer punto, para no perder precisión lejos del origen.
    let o = pol[0];
    for i in 0..n {
        let (p, q) = (pol[i], pol[(i + 1) % n]);
        let (px, py, qx, qy) = (p.x - o.x, p.y - o.y, q.x - o.x, q.y - o.y);
        let c = px * qy - qx * py;
        a += c;
        cx += (px + qx) * c;
        cy += (py + qy) * c;
    }
    if a.abs() < 1e-12 {
        return o;
    }
    Punto {
        x: o.x + cx / (3.0 * a),
        y: o.y + cy / (3.0 * a),
    }
}

/// Devuelve el polígono en sentido antihorario.
pub fn antihorario(mut pol: Vec<Punto>) -> Vec<Punto> {
    if area_con_signo(&pol) < 0.0 {
        pol.reverse();
    }
    pol
}

pub fn caja(pol: &[Punto]) -> Caja {
    Caja::de_puntos(pol).unwrap_or_default()
}

/// Separación entre cajas (0 si se tocan o se pisan).
pub fn distancia_cajas(a: &Caja, b: &Caja) -> f64 {
    let dx = (a.xmin - b.xmax).max(b.xmin - a.xmax).max(0.0);
    let dy = (a.ymin - b.ymax).max(b.ymin - a.ymax).max(0.0);
    dx.hypot(dy)
}

pub fn caja_dentro(adentro: &Caja, afuera: &Caja, tol: f64) -> bool {
    adentro.xmin >= afuera.xmin - tol
        && adentro.ymin >= afuera.ymin - tol
        && adentro.xmax <= afuera.xmax + tol
        && adentro.ymax <= afuera.ymax + tol
}

/// Distancia de `p` al segmento `ab`.
pub fn distancia_segmento(p: Punto, a: Punto, b: Punto) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}

/// Distancia de `p` al borde del polígono.
pub fn distancia_borde(p: Punto, pol: &[Punto]) -> f64 {
    let n = pol.len();
    (0..n)
        .map(|i| distancia_segmento(p, pol[i], pol[(i + 1) % n]))
        .fold(f64::INFINITY, f64::min)
}

/// Punto adentro (regla par-impar).
pub fn adentro(p: Punto, pol: &[Punto]) -> bool {
    let n = pol.len();
    let mut dentro = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (pol[i], pol[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            dentro = !dentro;
        }
        j = i;
    }
    dentro
}

/// `a` está dentro de `b`: todos sus vértices adentro o a menos de `tol` del
/// borde de `b`.
pub fn contenido(a: &[Punto], b: &[Punto], tol: f64) -> bool {
    a.iter()
        .all(|&p| adentro(p, b) || distancia_borde(p, b) <= tol)
}

/// Puntos del borde con un paso máximo de `paso` mm (los vértices incluidos).
pub fn densificar(pol: &[Punto], paso: f64) -> Vec<Punto> {
    let n = pol.len();
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b) = (pol[i], pol[(i + 1) % n]);
        let partes = ((a.x - b.x).hypot(a.y - b.y) / paso).ceil().max(1.0) as usize;
        for k in 0..partes {
            let t = k as f64 / partes as f64;
            r.push(Punto {
                x: a.x + (b.x - a.x) * t,
                y: a.y + (b.y - a.y) * t,
            });
        }
    }
    r
}

/// Distancia de Hausdorff dirigida de `a` a `b` (borde contra borde), con el
/// borde de `a` muestreado cada 1 mm. Corta apenas pasa `limite`.
pub fn hausdorff_dirigida(a: &[Punto], b: &[Punto], limite: f64) -> f64 {
    let mut maximo: f64 = 0.0;
    for p in densificar(a, 1.0) {
        let d = distancia_borde(p, b);
        maximo = maximo.max(d);
        if maximo > limite {
            return maximo;
        }
    }
    maximo
}

pub fn hausdorff(a: &[Punto], b: &[Punto], limite: f64) -> f64 {
    let d = hausdorff_dirigida(a, b, limite);
    if d > limite {
        return d;
    }
    d.max(hausdorff_dirigida(b, a, limite))
}

/// Douglas-Peucker sobre un polígono cerrado. Todo vértice original queda a
/// menos de `tol` del polígono simplificado.
pub fn simplificar(pol: &[Punto], tol: f64) -> Vec<Punto> {
    let n = pol.len();
    if n <= 4 {
        return pol.to_vec();
    }
    // Se parte en el vértice 0 y el más lejano a él.
    let lejos = (1..n)
        .max_by(|&i, &j| {
            let di = (pol[i].x - pol[0].x).hypot(pol[i].y - pol[0].y);
            let dj = (pol[j].x - pol[0].x).hypot(pol[j].y - pol[0].y);
            di.total_cmp(&dj)
        })
        .unwrap_or(n / 2);
    let mut queda = vec![false; n + 1];
    queda[0] = true;
    queda[lejos] = true;
    queda[n] = true;
    let punto = |i: usize| pol[i % n];
    let mut pila = vec![(0, lejos), (lejos, n)];
    while let Some((i, j)) = pila.pop() {
        if j <= i + 1 {
            continue;
        }
        let (a, b) = (punto(i), punto(j));
        let (k, d) = (i + 1..j)
            .map(|k| (k, distancia_segmento(punto(k), a, b)))
            .fold((i, -1.0), |acc, x| if x.1 > acc.1 { x } else { acc });
        if d > tol {
            queda[k] = true;
            pila.push((i, k));
            pila.push((k, j));
        }
    }
    (0..n).filter(|&i| queda[i]).map(|i| pol[i]).collect()
}

fn a_geo(pol: &[Punto]) -> Polygon<f64> {
    Polygon::new(
        LineString::from(pol.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()),
        vec![],
    )
}

/// Anillo exterior del polígono más grande (sin el punto de cierre repetido).
fn de_geo(mp: &geo::MultiPolygon<f64>) -> Option<Vec<Punto>> {
    let mayor = mp.0.iter().max_by(|a, b| {
        use geo::Area;
        a.unsigned_area().total_cmp(&b.unsigned_area())
    })?;
    let mut r: Vec<Punto> = mayor
        .exterior()
        .points()
        .map(|p| Punto { x: p.x(), y: p.y() })
        .collect();
    if r.len() > 1 && r.first() == r.last() {
        r.pop();
    }
    (r.len() >= 3).then(|| antihorario(r))
}

/// Unión de polígonos que se pisan; devuelve el contorno exterior de la parte
/// más grande.
pub fn unir(polis: &[&[Punto]]) -> Option<Vec<Punto>> {
    let mut acum = geo::MultiPolygon::new(vec![a_geo(polis.first()?)]);
    for p in &polis[1..] {
        acum = acum.union(&a_geo(p));
    }
    de_geo(&acum)
}

/// Área de la intersección de dos polígonos.
pub fn area_interseccion(a: &[Punto], b: &[Punto]) -> f64 {
    use geo::Area;
    a_geo(a).intersection(&a_geo(b)).unsigned_area()
}

/// Casco convexo, antihorario.
pub fn casco_convexo(puntos: &[Punto]) -> Vec<Punto> {
    use geo::ConvexHull;
    let mp = geo::MultiPoint::from(puntos.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>());
    let mut r: Vec<Punto> = mp.convex_hull().exterior().points().map(|p| Punto { x: p.x(), y: p.y() }).collect();
    if r.len() > 1 && r.first() == r.last() {
        r.pop();
    }
    antihorario(r)
}

/// Contorno de un grupo de polígonos para acomodarlo como una sola pieza:
/// siempre contiene a todos. Si se tocan, la unión (sin agujeros); si no,
/// un cierre morfológico (agrandar y achicar) que tapa los huecos chicos
/// entre partes, y si queda partido o no gana contra el casco convexo
/// ajustado por más de un 3 %, el casco.
pub fn contorno_conjunto(polis: &[&[Punto]]) -> Vec<Punto> {
    use geo::Area;
    if polis.len() == 1 {
        return polis[0].to_vec();
    }
    let todos: Vec<Punto> = polis.iter().flat_map(|p| p.iter().copied()).collect();
    let casco = casco_convexo(&todos);
    let area_casco = area(&casco);
    let mut union = geo::MultiPolygon::new(vec![a_geo(polis[0])]);
    for p in &polis[1..] {
        union = union.union(&a_geo(p));
    }
    let candidato = if union.0.len() == 1 {
        Some(union.clone())
    } else {
        // Cierre: agrandar hasta juntar y volver a achicar lo mismo.
        let c = caja(&todos);
        let lado = c.ancho().max(c.alto());
        [0.02, 0.05, 0.1, 0.2].iter().find_map(|f| {
            let d = lado * f;
            let estilo = BufferStyle::new(d).line_join(LineJoin::Round(0.1));
            let grande = union.buffer_with_style(estilo);
            if grande.0.len() != 1 {
                return None;
            }
            let estilo = BufferStyle::new(-d).line_join(LineJoin::Round(0.1));
            let cerrado = grande.buffer_with_style(estilo).union(&union);
            (cerrado.0.len() == 1).then_some(cerrado)
        })
    };
    match candidato {
        Some(mp) if mp.unsigned_area() < 0.97 * area_casco => {
            // Solo el anillo exterior: los agujeros no le sirven al acomodo.
            de_geo(&mp).unwrap_or(casco)
        }
        _ => casco,
    }
}

/// Agranda el polígono `d` mm con uniones redondas. El arco se aproxima con
/// cuerdas cada 0,1 rad, que quedan hasta `0,00125·d` adentro del círculo:
/// quien necesite un mínimo estricto lo suma a `d`.
pub fn agrandar(pol: &[Punto], d: f64) -> Option<Vec<Punto>> {
    if d <= 0.0 {
        return Some(pol.to_vec());
    }
    let estilo = BufferStyle::new(d).line_join(LineJoin::Round(0.1));
    de_geo(&a_geo(pol).buffer_with_style(estilo))
}

/// Grilla de los lados de un polígono, para buscar lados cercanos rápido.
pub struct IndiceBordes<'a> {
    pol: &'a [Punto],
    caja: Caja,
    celda: f64,
    nx: usize,
    ny: usize,
    celdas: Vec<Vec<u32>>,
}

impl<'a> IndiceBordes<'a> {
    pub fn new(pol: &'a [Punto], celda: f64) -> Self {
        let caja = caja(pol);
        let nx = ((caja.ancho() / celda).ceil() as usize).clamp(1, 512);
        let ny = ((caja.alto() / celda).ceil() as usize).clamp(1, 512);
        let mut indice = IndiceBordes {
            pol,
            caja,
            celda,
            nx,
            ny,
            celdas: vec![Vec::new(); nx * ny],
        };
        let n = pol.len();
        for i in 0..n {
            let c = Caja::de_puntos([&pol[i], &pol[(i + 1) % n]]).unwrap_or_default();
            let (x0, y0, x1, y1) = indice.rango(&c, 0.0);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    indice.celdas[y * nx + x].push(i as u32);
                }
            }
        }
        indice
    }

    pub fn caja(&self) -> Caja {
        self.caja
    }

    fn rango(&self, c: &Caja, radio: f64) -> (usize, usize, usize, usize) {
        let f = |v: f64, o: f64, n: usize| (((v - o) / self.celda).floor().max(0.0) as usize).min(n - 1);
        (
            f(c.xmin - radio, self.caja.xmin, self.nx),
            f(c.ymin - radio, self.caja.ymin, self.ny),
            f(c.xmax + radio, self.caja.xmin, self.nx),
            f(c.ymax + radio, self.caja.ymin, self.ny),
        )
    }

    /// Lados (índice `i` = de `pol[i]` a `pol[i+1]`) que pueden estar a menos
    /// de `radio` de la caja `c`. Puede repetir lados.
    pub fn cerca(&self, c: &Caja, radio: f64, mut f: impl FnMut(usize)) {
        let ext = Caja {
            xmin: c.xmin - radio,
            ymin: c.ymin - radio,
            xmax: c.xmax + radio,
            ymax: c.ymax + radio,
        };
        if ext.interseccion(&self.caja).is_none() {
            return;
        }
        let (x0, y0, x1, y1) = self.rango(c, radio);
        for y in y0..=y1 {
            for x in x0..=x1 {
                for &i in &self.celdas[y * self.nx + x] {
                    f(i as usize);
                }
            }
        }
    }

    /// Distancia de `p` al borde si es menor o igual a `radio`; si no, infinito.
    pub fn distancia(&self, p: Punto, radio: f64) -> f64 {
        let n = self.pol.len();
        let mut d = f64::INFINITY;
        let c = Caja { xmin: p.x, ymin: p.y, xmax: p.x, ymax: p.y };
        self.cerca(&c, radio, |i| {
            d = d.min(distancia_segmento(p, self.pol[i], self.pol[(i + 1) % n]));
        });
        if d <= radio { d } else { f64::INFINITY }
    }
}

/// Hausdorff simétrica entre bordes, muestreada cada 1 mm; devuelve un valor
/// mayor que `limite` apenas lo supera.
pub fn hausdorff_rapida(a: &[Punto], b: &[Punto], limite: f64) -> f64 {
    let celda = (limite * 4.0).max(5.0);
    let mut maximo: f64 = 0.0;
    for (x, y) in [(a, b), (b, a)] {
        let indice = IndiceBordes::new(y, celda);
        for p in densificar(x, 1.0) {
            let d = indice.distancia(p, limite);
            if d.is_infinite() {
                return f64::INFINITY;
            }
            maximo = maximo.max(d);
        }
    }
    maximo
}

/// Distancia mínima entre dos segmentos (0 si se cruzan).
pub fn distancia_segmentos(a: Punto, b: Punto, c: Punto, d: Punto) -> f64 {
    if se_cruzan(a, b, c, d) {
        return 0.0;
    }
    distancia_segmento(a, c, d)
        .min(distancia_segmento(b, c, d))
        .min(distancia_segmento(c, a, b))
        .min(distancia_segmento(d, a, b))
}

fn orientacion(a: Punto, b: Punto, c: Punto) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

pub fn se_cruzan(a: Punto, b: Punto, c: Punto, d: Punto) -> bool {
    let (o1, o2) = (orientacion(a, b, c), orientacion(a, b, d));
    let (o3, o4) = (orientacion(c, d, a), orientacion(c, d, b));
    (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0) && o1 != 0.0 && o2 != 0.0 && o3 != 0.0 && o4 != 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Punto {
        Punto { x, y }
    }

    #[test]
    fn giro_y_composicion_son_rigidos() {
        let m = luego(giro(90.0), traslacion(10.0, 0.0));
        let q = aplicar(&m, p(1.0, 0.0));
        assert!((q.x - 10.0).abs() < 1e-12 && (q.y - 1.0).abs() < 1e-12);
        assert!((determinante(&m) - 1.0).abs() < 1e-12);
        assert!((angulo(&m) - 90.0).abs() < 1e-9);
    }

    #[test]
    fn simplificar_respeta_la_tolerancia() {
        let circulo: Vec<Punto> = (0..720)
            .map(|i| {
                let t = (i as f64).to_radians() / 2.0;
                p(100.0 * t.cos(), 100.0 * t.sin())
            })
            .collect();
        let s = simplificar(&circulo, 0.5);
        assert!(s.len() < 60, "{} puntos", s.len());
        for q in &circulo {
            assert!(distancia_borde(*q, &s) <= 0.5 + 1e-9);
        }
    }

    #[test]
    fn agrandar_contiene_al_original() {
        let l = vec![p(0.0, 0.0), p(30.0, 0.0), p(30.0, 10.0), p(10.0, 10.0), p(10.0, 30.0), p(0.0, 30.0)];
        let g = agrandar(&l, 2.0).unwrap();
        for q in densificar(&l, 0.5) {
            assert!(adentro(q, &g) && distancia_borde(q, &g) >= 2.0 * (1.0 - 0.0013));
        }
        assert!((area(&g) - area(&l)).abs() > 100.0);
    }
}
