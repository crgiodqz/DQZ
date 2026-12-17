//! Grupos (cambio G): piezas encimadas que se juntan solas, grupos a mano
//! con un descarte suelto, y el PDF de salida que los respeta.

use std::sync::atomic::AtomicBool;

use dqz_motor::geom;
use dqz_motor::pdf_in::Punto;
use dqz_motor::sesion::{self, GrupoManual, ParametrosAcomodo};
use lopdf::{Document, Object, Stream, dictionary};

/// Página de 1000 x 1000 pt: A (300 x 600), B (250 x 250) que pisa el borde
/// de A con el 60 % de su área, C aparte y un recorte triangular vacío.
fn pdf_sintetico() -> Vec<u8> {
    let mut c = String::from("0 0 0 RG 1 w 1 0 0 rg\n");
    c += "100 100 300 600 re b\n";
    c += "0 0 1 rg 250 300 250 250 re b\n";
    c += "0 1 0 rg 650 100 250 250 re b\n";
    c += "q 600 600 m 950 600 l 775 950 l h W n Q\n";
    let mut doc = Document::with_version("1.7");
    let paginas = doc.new_object_id();
    let flujo = doc.add_object(Stream::new(dictionary! {}, c.into_bytes()));
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
        "MediaBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "Resources" => dictionary! {},
    });
    doc.objects.insert(
        paginas,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![pagina.into()], "Count" => 1 }),
    );
    let catalogo = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => paginas });
    doc.trailer.set("Root", catalogo);
    let mut v = Vec::new();
    doc.save_to(&mut v).unwrap();
    v
}

#[test]
fn contorno_conjunto_contiene_y_tapa_huecos() {
    let cuadrado = |x: f64, y: f64, l: f64| {
        vec![Punto { x, y }, Punto { x: x + l, y }, Punto { x: x + l, y: y + l }, Punto { x, y: y + l }]
    };
    let a = cuadrado(0.0, 0.0, 100.0);
    let b = cuadrado(50.0, 50.0, 100.0);
    let u = geom::contorno_conjunto(&[&a, &b]);
    // Se tocan: la unión exacta (7 lados, área 17 500).
    assert!((geom::area(&u) - 17_500.0).abs() < 1.0, "{}", geom::area(&u));
    // Separados: contiene a los dos y no es más grande que el casco.
    let c = cuadrado(300.0, 0.0, 100.0);
    let j = geom::contorno_conjunto(&[&a, &c]);
    assert!(geom::contenido(&a, &j, 0.01) && geom::contenido(&c, &j, 0.01));
    let todos: Vec<Punto> = a.iter().chain(&c).copied().collect();
    assert!(geom::area(&j) <= geom::area(&geom::casco_convexo(&todos)) + 1.0);
}

#[test]
fn juntar_encimadas_y_grupo_a_mano_con_descarte() {
    let dir = std::env::temp_dir().join(format!("dqz-grupos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = dir.join("grupos.pdf");
    std::fs::write(&pdf, pdf_sintetico()).unwrap();
    let an = sesion::analizar(&pdf, |_| {}).unwrap();
    let r = an.resumen();
    assert_eq!(r.piezas.len(), 3, "{:?}", r.descartes.iter().map(|d| d.motivo).collect::<Vec<_>>());
    // A es la más grande; B la pisa.
    let id_de = |w: f64| r.piezas.iter().find(|p| (p.caja.ancho() - w * 25.4 / 72.0).abs() < 1.0).unwrap().id;
    let (a, c) = (id_de(300.0), r.piezas.iter().find(|p| p.caja.xmin > 200.0).unwrap().id);
    let b = r.piezas.iter().find(|p| p.id != a && p.id != c).unwrap().id;
    let mut ab = vec![a, b];
    ab.sort();
    assert_eq!(r.juntadas, vec![ab]);
    let d = r.descartes.iter().find(|d| d.agrupable).expect("el recorte suelto se puede agrupar");

    let p = ParametrosAcomodo {
        ancho_cm: 60.0,
        tiempo_s: 2.0,
        grupos: vec![GrupoManual { piezas: vec![c], descartes: vec![d.id] }],
        ..Default::default()
    };
    let mut ac = an.preparar(&p).unwrap();
    let res = ac.buscar(2.0, &AtomicBool::new(false), |_| {}).unwrap();
    assert!(res.verificacion.ok);
    assert_eq!(res.piezas, 3);
    let m = |id: usize| res.ubicaciones.iter().find(|u| u.pieza == id).unwrap().matriz;
    let igual = |x: [f64; 6], y: [f64; 6]| x.iter().zip(&y).all(|(p, q)| (p - q).abs() < 1e-9);
    assert!(igual(m(a), m(b)), "A y B se mueven juntas");
    assert_eq!(res.descartes.len(), 1);
    assert!(igual(res.descartes[0].matriz, m(c)), "el recorte va con C");

    let salida = dir.join("salida.pdf");
    let inf = sesion::exportar(&an, &ac, &salida, None, true, |_, _| {}).unwrap();
    assert!(inf.verificacion_ok, "{:?}", inf.errores_verificacion);
    let doc = Document::load(&salida).unwrap();
    let con_descarte = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.has(b"DQZDescarte"))
        .count();
    assert_eq!(con_descarte, 1);

    // Sin juntar, un grupo a mano con algo que no se puede agrupar falla.
    let malo = ParametrosAcomodo {
        ancho_cm: 60.0,
        grupos: vec![GrupoManual { piezas: vec![], descartes: vec![999] }],
        juntar_adentro: false,
        ..Default::default()
    };
    assert_eq!(an.preparar(&malo).err().unwrap().codigo, "parametros");

    // Un descarte solo (un dudoso) también se puede acomodar como grupo propio.
    let solo = ParametrosAcomodo {
        ancho_cm: 60.0,
        tiempo_s: 2.0,
        grupos: vec![GrupoManual { piezas: vec![], descartes: vec![d.id] }],
        ..Default::default()
    };
    let mut ac = an.preparar(&solo).unwrap();
    let res = ac.buscar(2.0, &AtomicBool::new(false), |_| {}).unwrap();
    assert!(res.verificacion.ok);
    assert_eq!(res.piezas, 3);
    assert_eq!(res.descartes.len(), 1);
    let salida = dir.join("solo.pdf");
    let inf = sesion::exportar(&an, &ac, &salida, None, true, |_, _| {}).unwrap();
    assert!(inf.verificacion_ok, "{:?}", inf.errores_verificacion);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn analisis_cancelado_corta_con_error() {
    let dir = std::env::temp_dir().join(format!("dqz-cancelar-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = dir.join("c.pdf");
    std::fs::write(&pdf, pdf_sintetico()).unwrap();
    // Cancelar a mitad de camino: al pasar a "interpretando".
    let cancelar = AtomicBool::new(false);
    let mut etapas = Vec::new();
    let r = sesion::analizar_cancelable(&pdf, &cancelar, |e| {
        etapas.push(e.to_string());
        if e == "leyendo" {
            cancelar.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    assert_eq!(r.err().unwrap().codigo, "cancelado");
    assert_eq!(etapas, vec!["leyendo"]);
    // Sin cancelar, el mismo archivo se analiza bien.
    assert!(sesion::analizar_cancelable(&pdf, &AtomicBool::new(false), |_| {}).is_ok());
    let _ = std::fs::remove_dir_all(dir);
}