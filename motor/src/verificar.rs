//! Verificación independiente de un acomodo sobre los contornos reales (no
//! los simplificados que usó el motor): superposiciones, separación mínima,
//! ancho y que todas las matrices sean giros sin espejo.

use serde::Serialize;

use crate::geom::{self, IndiceBordes, Matriz};
use crate::pdf_in::{Caja, Punto};

#[derive(Clone, Debug, Serialize)]
pub struct Verificacion {
    pub piezas: usize,
    /// Pares de piezas (índices de la lista recibida) que se pisan o tocan.
    pub superposiciones: Vec<(usize, usize)>,
    /// Distancia mínima medida entre contornos de piezas distintas (mm). Si
    /// ningún par está a menos de `radio`, vale `radio` como cota inferior.
    pub separacion_minima: f64,
    pub par_minimo: Option<(usize, usize)>,
    pub radio: f64,
    pub caja: Caja,
    pub ancho_ok: bool,
    /// Todas las matrices son rígidas con determinante +1.
    pub rigidas_ok: bool,
    pub separacion_ok: bool,
    pub ok: bool,
}

/// `contornos[i]` en mm de página y `matrices[i]` su ubicación en el pliego.
/// `tol` es la tolerancia de medición (mm) para la separación y el ancho.
pub fn verificar(
    contornos: &[&[Punto]],
    matrices: &[Matriz],
    ancho: f64,
    separacion: f64,
    tol: f64,
) -> Verificacion {
    let rigidas_ok = matrices.iter().all(|m| {
        (geom::determinante(m) - 1.0).abs() < 1e-9
            && (m[0] * m[0] + m[1] * m[1] - 1.0).abs() < 1e-9
            && (m[0] - m[3]).abs() < 1e-9
            && (m[1] + m[2]).abs() < 1e-9
    });
    let puestos: Vec<Vec<Punto>> = contornos
        .iter()
        .zip(matrices)
        .map(|(c, m)| geom::transformar(m, c))
        .collect();
    let cajas: Vec<Caja> = puestos.iter().map(|p| geom::caja(p)).collect();
    let caja = cajas
        .iter()
        .copied()
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default();
    let ancho_ok = caja.xmin >= -tol && caja.xmax <= ancho + tol;

    let radio = (2.0 * separacion).max(30.0);
    let indices: Vec<IndiceBordes> = puestos.iter().map(|p| IndiceBordes::new(p, 20.0)).collect();
    let mut superposiciones = Vec::new();
    let mut separacion_minima = radio;
    let mut par_minimo = None;
    for i in 0..puestos.len() {
        for j in i + 1..puestos.len() {
            if geom::distancia_cajas(&cajas[i], &cajas[j]) > radio {
                continue;
            }
            let d = distancia(&puestos[i], &indices[j], &puestos[j], radio);
            let pisa = d <= 0.0
                || geom::adentro(puestos[i][0], &puestos[j])
                || geom::adentro(puestos[j][0], &puestos[i]);
            if pisa {
                superposiciones.push((i, j));
            }
            let d = if pisa { 0.0 } else { d };
            if d < separacion_minima {
                separacion_minima = d;
                par_minimo = Some((i, j));
            }
        }
    }
    let separacion_ok = superposiciones.is_empty() && separacion_minima >= separacion - tol;
    Verificacion {
        piezas: puestos.len(),
        superposiciones,
        separacion_minima,
        par_minimo,
        radio,
        caja,
        ancho_ok,
        rigidas_ok,
        separacion_ok,
        ok: ancho_ok && rigidas_ok && separacion_ok,
    }
}

/// Distancia mínima entre los bordes de `a` y `b` (0 si se cruzan), o
/// infinito si es mayor que `radio`.
fn distancia(a: &[Punto], indice_b: &IndiceBordes, b: &[Punto], radio: f64) -> f64 {
    let (na, nb) = (a.len(), b.len());
    let mut d = f64::INFINITY;
    for i in 0..na {
        let (p, q) = (a[i], a[(i + 1) % na]);
        let c = Caja::de_puntos([&p, &q]).unwrap_or_default();
        let limite = d.min(radio);
        indice_b.cerca(&c, limite, |k| {
            d = d.min(geom::distancia_segmentos(p, q, b[k], b[(k + 1) % nb]));
        });
        if d == 0.0 {
            return 0.0;
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuadrado(x: f64, y: f64, l: f64) -> Vec<Punto> {
        vec![
            Punto { x, y },
            Punto { x: x + l, y },
            Punto { x: x + l, y: y + l },
            Punto { x, y: y + l },
        ]
    }

    #[test]
    fn mide_separacion_y_superposicion() {
        let a = cuadrado(0.0, 0.0, 100.0);
        let b = cuadrado(110.0, 0.0, 100.0);
        let id = geom::IDENTIDAD;
        let v = verificar(&[&a, &b], &[id, id], 210.0, 10.0, 0.1);
        assert!(v.ok, "{v:?}");
        assert!((v.separacion_minima - 10.0).abs() < 1e-9);

        let v = verificar(&[&a, &b], &[id, id], 210.0, 12.0, 0.1);
        assert!(!v.separacion_ok);

        let c = cuadrado(50.0, 50.0, 100.0);
        let v = verificar(&[&a, &c], &[id, id], 210.0, 1.0, 0.1);
        assert_eq!(v.superposiciones, vec![(0, 1)]);

        // Uno dentro del otro, sin bordes que se crucen.
        let chico = cuadrado(40.0, 40.0, 10.0);
        let v = verificar(&[&a, &chico], &[id, id], 210.0, 1.0, 0.1);
        assert_eq!(v.superposiciones, vec![(0, 1)]);
    }

    #[test]
    fn rechaza_espejo_y_ancho() {
        let a = cuadrado(0.0, 0.0, 100.0);
        let espejo = [-1.0, 0.0, 0.0, 1.0, 100.0, 0.0];
        let v = verificar(&[&a], &[espejo], 100.0, 10.0, 0.1);
        assert!(v.ancho_ok && !v.rigidas_ok && !v.ok);

        let v = verificar(&[&a], &[geom::traslacion(5.0, 0.0)], 100.0, 10.0, 0.1);
        assert!(!v.ancho_ok);
    }
}
