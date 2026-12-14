//! Detección, agrupado y acomodo con geometría sintética.

use std::time::Duration;

use dqz_motor::acomodo::{self, OpcionesAcomodo};
use dqz_motor::geom;
use dqz_motor::pdf_in::{Objeto, Pagina, Punto, Regla, Subtrazado, Tipo};
use dqz_motor::piezas::{self, Motivo, Opciones, Pieza};
use dqz_motor::verificar;

fn p(x: f64, y: f64) -> Punto {
    Punto { x, y }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Vec<Punto> {
    vec![p(x, y), p(x + w, y), p(x + w, y + h), p(x, y + h)]
}

/// L de 300 x 200 con brazo de 100, con el codo en (x, y).
fn ele(x: f64, y: f64) -> Vec<Punto> {
    vec![
        p(x, y),
        p(x + 300.0, y),
        p(x + 300.0, y + 100.0),
        p(x + 100.0, y + 100.0),
        p(x + 100.0, y + 200.0),
        p(x, y + 200.0),
    ]
}

fn objeto(tipo: Tipo, puntos: Vec<Punto>, clip: Option<usize>) -> Objeto {
    let caja = dqz_motor::pdf_in::Caja::de_puntos(&puntos);
    Objeto {
        tipo,
        subtrazados: vec![Subtrazado { puntos, cerrado: true }],
        caja,
        grosor: if tipo.traza() { 0.1 } else { 0.0 },
        clip,
        padre: None,
        operador_pagina: 0,
    }
}

fn pagina_de_prueba() -> Pagina {
    let relleno = Tipo::Trazado { operador: "b*" };
    let trazo = Tipo::Trazado { operador: "s" };
    let clip = Tipo::Clip { regla: Regla::NoCero };
    let mut o = vec![
        // 0: marco del pliego (solo trazo).
        objeto(trazo, rect(0.0, 0.0, 1000.0, 2000.0), None),
        // 1-3: pieza L repetida (relleno, recorte y trazo corrido 2 mm).
        objeto(relleno, ele(50.0, 50.0), None),
        objeto(clip, ele(50.0, 50.0), None),
        objeto(trazo, ele(51.0, 52.0), None),
        // 4: pieza rectangular con un diseño (5) y una foto recortada (6, 7).
        objeto(relleno, rect(500.0, 500.0, 300.0, 400.0), None),
        objeto(Tipo::Trazado { operador: "f" }, rect(550.0, 550.0, 100.0, 100.0), None),
        objeto(clip, rect(600.0, 700.0, 150.0, 150.0), None),
        objeto(Tipo::Imagen, rect(600.0, 700.0, 150.0, 150.0), Some(6)),
        // 8, 9: foto suelta fuera del marco.
        objeto(clip, rect(3000.0, 0.0, 400.0, 400.0), None),
        objeto(Tipo::Imagen, rect(3000.0, 0.0, 400.0, 400.0), Some(8)),
        // 10: pieza L girada 90° fuera del marco.
        objeto(relleno, geom::transformar(&geom::luego(geom::giro(90.0), geom::traslacion(2000.0, 0.0)), &ele(0.0, 0.0)), None),
    ];
    // 11: pieza L espejada (no puede agruparse con las otras).
    let espejo: Vec<Punto> = ele(0.0, 0.0).iter().map(|q| p(1500.0 - q.x, 1000.0 + q.y)).collect();
    o.push(objeto(relleno, espejo, None));
    Pagina { objetos: o, ..Default::default() }
}

#[test]
fn detecta_piezas_marco_y_descartes() {
    let det = piezas::detectar(&pagina_de_prueba(), &Opciones::default());
    assert_eq!(det.marcos.len(), 1);
    assert_eq!(det.piezas.len(), 4, "{:?}", det.descartes);
    let en_marco = det.piezas.iter().filter(|p| p.marco == Some(0)).count();
    assert_eq!(en_marco, 2);
    // La L repetida es una sola pieza que cubre las tres copias.
    let l = det.piezas.iter().find(|p| p.objetos.contains(&1)).unwrap();
    assert_eq!(l.objetos, vec![1, 2, 3]);
    assert!(geom::contenido(&ele(51.0, 52.0), &l.contorno, 1e-6));
    let motivos: Vec<Motivo> = det.descartes.iter().map(|d| d.motivo).collect();
    assert!(motivos.contains(&Motivo::Marco));
    assert!(motivos.contains(&Motivo::Contenido));
    assert_eq!(motivos.iter().filter(|m| **m == Motivo::RecorteDeImagen).count(), 2);
    assert_eq!(det.dudosos().count(), 0);
}

fn pieza(id: usize, contorno: Vec<Punto>) -> Pieza {
    let contorno = geom::antihorario(contorno);
    Pieza {
        id,
        area: geom::area(&contorno),
        caja: geom::caja(&contorno),
        contorno,
        grosor: 0.0,
        objetos: vec![],
        marco: None,
    }
}

#[test]
fn agrupa_por_giro_y_nunca_por_espejo() {
    let base = ele(0.0, 0.0);
    let girada = geom::transformar(&geom::luego(geom::giro(270.0), geom::traslacion(900.0, 900.0)), &base);
    let espejada: Vec<Punto> = base.iter().map(|q| p(-q.x, q.y)).collect();
    let ps = vec![pieza(0, base.clone()), pieza(1, girada), pieza(2, espejada)];
    let (grupos, a_ref) = piezas::agrupar(&ps, &Opciones::default());
    assert_eq!(grupos.len(), 2);
    assert_eq!(grupos[0].miembros, vec![0, 1]);
    assert_eq!(grupos[1].miembros, vec![2]);
    for m in &a_ref {
        assert!((geom::determinante(m) - 1.0).abs() < 1e-9);
    }
    // La girada, llevada a la referencia, coincide con ella.
    let llevada = geom::transformar(&a_ref[1], &ps[1].contorno);
    assert!(geom::hausdorff(&llevada, &ps[0].contorno, 1.0) < 1e-6);
}

#[test]
fn la_forma_de_acomodo_nunca_es_mas_chica() {
    let curva: Vec<Punto> = (0..400)
        .map(|i| {
            let t = (i as f64) * std::f64::consts::TAU / 400.0;
            let r = 200.0 + 30.0 * (5.0 * t).sin();
            p(r * t.cos(), r * t.sin())
        })
        .collect();
    let ps = vec![pieza(0, curva)];
    let op = Opciones::default();
    let (grupos, _) = piezas::agrupar(&ps, &op);
    let forma = piezas::forma_para_acomodar(&ps, &grupos[0], &op);
    assert!(forma.len() < ps[0].contorno.len());
    for q in geom::densificar(&ps[0].contorno, 0.5) {
        assert!(geom::adentro(q, &forma));
    }
}

#[test]
fn acomoda_sin_superponer_ni_espejar() {
    let ps: Vec<Pieza> = (0..4).map(|i| pieza(i, ele(400.0 * i as f64, 0.0))).collect();
    let op = Opciones::default();
    let (grupos, a_ref) = piezas::agrupar(&ps, &op);
    assert_eq!(grupos.len(), 1);
    let formas: Vec<_> = grupos.iter().map(|g| piezas::forma_para_acomodar(&ps, g, &op)).collect();
    let opa = OpcionesAcomodo {
        ancho: 420.0,
        separacion: 10.0,
        giro: 90.0,
        tiempo: Duration::from_secs(2),
        semilla: 7,
        corridas: 1,
        progreso: false,
    };
    let ac = acomodo::acomodar(&ps, &grupos, &a_ref, &formas, &opa).unwrap();
    assert_eq!(ac.ubicaciones.len(), 4);
    for u in &ac.ubicaciones {
        let k = u.giro / 90.0;
        assert!((k - k.round()).abs() < 1e-6, "giro {}", u.giro);
    }
    let contornos: Vec<&[Punto]> = ac.ubicaciones.iter().map(|u| &ps[u.pieza].contorno[..]).collect();
    let matrices: Vec<_> = ac.ubicaciones.iter().map(|u| u.matriz).collect();
    let v = verificar::verificar(&contornos, &matrices, opa.ancho, opa.separacion, 0.1);
    assert!(v.ok, "{v:?}");
    // 4 L de 4 dm² en 42 cm de ancho: no puede ser más corto que el área.
    assert!(ac.largo >= 4.0 * 40_000.0 / 420.0);
    assert!(ac.largo < 1600.0, "largo {}", ac.largo);
}
