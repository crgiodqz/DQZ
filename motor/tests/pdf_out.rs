//! Salida con un PDF sintético chico: poda por pieza, recursos idénticos,
//! nada de espejos y reanálisis de la salida.

use dqz_motor::geom;
use dqz_motor::pdf_in::{self, MM_POR_PUNTO};
use dqz_motor::pdf_out::{self, Colocacion, OpcionesSalida};
use dqz_motor::piezas::{self, Deteccion, Opciones};
use dqz_motor::verificar_salida;
use lopdf::{Document, Object, Stream, dictionary};

/// Página de 1600 x 500 pt con:
/// - un marco trazado `0 0 1000 400 re S` que pasa por el borde de la pieza A;
/// - pieza A: una L en el origen, recortada (PowerClip) con franjas en un
///   espacio ICC, una imagen adentro, su trazo y un talle "M" adentro;
/// - pieza B: un rectángulo a 0,4 pt de A, con franjas y una "X" recortadas;
/// - un bloque mezclado: un cuadrado azul dentro de A y un texto suelto;
/// - un texto suelto y una imagen suelta recortada fuera del marco.
const CONTENIDO: &str = "/OC /Pr0 BDC
/GS0 gs
0 0 0 RG 1 w
0 0 1000 400 re S
q
0 0 m 400 0 l 400 150 l 150 150 l 150 300 l 0 300 l h W n
/CS0 cs 0 0 0 1 scn
-20 0 440 40 re -20 80 440 40 re -20 160 440 40 re -20 240 440 40 re f
q 100 0 0 100 20 20 cm /Im0 Do Q
Q
0 0 0 RG 0.5 w
0 0 m 400 0 l 400 150 l 150 150 l 150 300 l 0 300 l h S
BT /F1 12 Tf 20 200 Td (M) Tj ET
q
400.4 50 400 300 re W n
0 1 0 rg 380 50 440 40 re 380 130 440 40 re 380 210 440 40 re f
1 0 0 RG 400.4 50 m 800.4 350 l 800.4 50 m 400.4 350 l S
Q
0.5 w 400.4 50 400 300 re S
q 0 0 1 rg 30 30 50 50 re f BT /F1 10 Tf 950 380 Td (x) Tj ET Q
BT /F1 12 Tf 600 380 Td (S) Tj ET
q 1200 0 300 300 re W n q 300 0 0 300 1200 0 cm /Im0 Do Q Q
EMC
";

fn documento() -> Document {
    let mut doc = Document::with_version("1.7");
    let icc = doc.add_object(Stream::new(dictionary! { "N" => 4 }, b"perfil ICC de prueba".to_vec()));
    let ocg = doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Capa 1") });
    let imagen = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB",
        },
        vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
    ));
    let fuente = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let gs = doc.add_object(dictionary! { "Type" => "ExtGState", "CA" => 1, "ca" => 1 });
    let suelta = doc.add_object(Stream::new(dictionary! { "Subtype" => "Image" }, vec![0; 3]));
    let recursos = dictionary! {
        "XObject" => dictionary! { "Im0" => imagen, "ImSinUso" => suelta },
        "Font" => dictionary! { "F1" => fuente },
        "ExtGState" => dictionary! { "GS0" => gs },
        "Properties" => dictionary! { "Pr0" => ocg },
        "ColorSpace" => dictionary! { "CS0" => vec![Object::Name(b"ICCBased".to_vec()), icc.into()] },
    };
    let paginas = doc.new_object_id();
    let mut flujo = Stream::new(dictionary! {}, CONTENIDO.as_bytes().to_vec());
    flujo.compress().unwrap();
    let flujo = doc.add_object(flujo);
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
        "MediaBox" => vec![0.into(), 0.into(), 1600.into(), 500.into()],
        "Resources" => recursos,
        "Group" => dictionary! { "Type" => "Group", "S" => "Transparency", "CS" => "DeviceCMYK" },
        "Annots" => vec![],
    });
    doc.objects.insert(
        paginas,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![pagina.into()], "Count" => 1 }),
    );
    let catalogo = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => paginas,
        "OCProperties" => dictionary! {
            "OCGs" => vec![ocg.into()],
            "D" => dictionary! { "ON" => vec![ocg.into()], "Order" => vec![ocg.into()] },
        },
        "OutputIntents" => vec![Object::Dictionary(dictionary! {
            "Type" => "OutputIntent", "S" => "GTS_PDFX", "DestOutputProfile" => icc,
        })],
        "PageLabels" => dictionary! {},
    });
    doc.trailer.set("Root", catalogo);
    doc
}

fn analizar(doc: &Document) -> (pdf_in::Pagina, Deteccion) {
    let pagina = pdf_in::leer_documento(doc).unwrap();
    let det = piezas::detectar(&pagina, &Opciones::default());
    (pagina, det)
}

/// Índices de A (en el origen) y B.
fn piezas_ab(det: &Deteccion) -> (usize, usize) {
    assert_eq!(det.piezas.len(), 2, "{:?}", det.descartes);
    let a = det.piezas.iter().position(|p| p.caja.xmin.abs() < 1.0).unwrap();
    (a, 1 - a)
}

fn colocaciones(det: &Deteccion) -> Vec<Colocacion> {
    let (a, b) = piezas_ab(det);
    let ca = det.piezas[a].caja;
    let cb = det.piezas[b].caja;
    vec![
        // A girada 90°.
        Colocacion {
            pieza: a,
            matriz: geom::luego(geom::giro(90.0), geom::traslacion(ca.ymax + 5.0, 0.0)),
        },
        // B solo corrida.
        Colocacion { pieza: b, matriz: geom::traslacion(130.0 - cb.xmin, 1.0 - cb.ymin) },
    ]
}

fn exportar(unidad: f64) -> (Document, Document, Vec<Colocacion>) {
    let original = documento();
    let mut doc = original.clone();
    let (pagina, det) = analizar(&doc);
    let col = colocaciones(&det);
    let op = OpcionesSalida { unidad, ..Default::default() };
    let inf = pdf_out::exportar(&mut doc, &pagina, &det, &col, 300.0, 150.0, &op).unwrap();
    assert_eq!(inf.piezas, 2);
    assert!(inf.advertencias.is_empty(), "{:?}", inf.advertencias);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    (original, Document::load_mem(&bytes).unwrap(), col)
}

fn contenido_forma(salida: &Document, nombre: &str) -> String {
    let pid = pdf_in::pagina_principal(salida).unwrap();
    let x = pdf_in::heredado(salida, pid, b"Resources").unwrap().as_dict().unwrap();
    let x = x.get(b"XObject").unwrap().as_dict().unwrap();
    let id = x.get(nombre.as_bytes()).unwrap().as_reference().unwrap();
    let s = salida.get_object(id).unwrap().as_stream().unwrap();
    String::from_utf8(s.decompressed_content().unwrap()).unwrap()
}

#[test]
fn poda_por_pieza() {
    let (_, salida, _) = exportar(1.0);
    let a = contenido_forma(&salida, "DQZ0");
    let b = contenido_forma(&salida, "DQZ1");
    // A: su recorte, franjas ICC, imagen, trazo, talle y el cuadrado del bloque
    // mezclado; ni el marco, ni B, ni textos ni imágenes sueltas.
    for esta in ["150 300 l 0 300 l h W n", "/CS0 cs", "/Im0 Do", "(M) Tj", "30 30 50 50 re f", "/F1 10 Tf", "/OC /Pr0 BDC", "EMC"] {
        assert!(a.contains(esta), "falta «{esta}» en A:\n{a}");
    }
    for no in ["1000 400 re", "400.4", "(x) Tj", "(S) Tj", "1200 0 cm", "1200 0 300 300 re"] {
        assert!(!a.contains(no), "sobra «{no}» en A:\n{a}");
    }
    // B: su recorte, franjas, la X y su trazo; nada de A.
    for esta in ["400.4 50 400 300 re W n", "800.4 350 l", "400.4 50 400 300 re S"] {
        assert!(b.contains(esta), "falta «{esta}» en B:\n{b}");
    }
    for no in ["1000 400 re", "(M) Tj", "/Im0 Do", "150 150 l", "30 30 50 50 re", "(S) Tj"] {
        assert!(!b.contains(no), "sobra «{no}» en B:\n{b}");
    }
}

#[test]
fn verificacion_estructural_y_reanalisis() {
    for unidad in [1.0, 10.0] {
        let (original, salida, col) = exportar(unidad);
        let v = verificar_salida::verificar_salida(&original, &salida).unwrap();
        assert!(v.ok, "unidad {unidad}: {v:#?}");
        assert!(v.streams_comparados >= 2, "{v:?}");
        assert_eq!(v.piezas_detectadas, 2);
        assert_eq!(v.piezas_coinciden, 2);
        assert!((v.largo_pagina - 150.0).abs() < 1e-3 && (v.ancho_pagina - 300.0).abs() < 1e-3);

        // La página: tamaño, /UserUnit, /Group y catálogo.
        let pid = pdf_in::pagina_principal(&salida).unwrap();
        let pag = salida.get_dictionary(pid).unwrap();
        let caja = pag.get(b"MediaBox").unwrap().as_array().unwrap();
        let alto = caja[3].as_float().unwrap() as f64;
        assert!((alto * MM_POR_PUNTO * unidad - 150.0).abs() < 1e-3);
        assert_eq!(pag.has(b"UserUnit"), unidad != 1.0);
        assert!(pag.has(b"Group") && !pag.has(b"Annots"));
        let cat = salida.catalog().unwrap();
        assert!(cat.has(b"OCProperties") && cat.has(b"OutputIntents") && !cat.has(b"PageLabels"));

        // La imagen sin uso no se copia; la usada, sí, con los mismos bytes.
        let imagenes = salida
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image"))
            .count();
        assert_eq!(imagenes, 1);

        // API para la comparación visual.
        let c = verificar_salida::piezas_para_comparar(&original, &salida).unwrap();
        assert_eq!(c.piezas.len(), 2);
        assert_eq!(c.unidad_salida, unidad);
        for (p, esperada) in c.piezas.iter().zip(&col) {
            assert_eq!(p.pieza, esperada.pieza);
            for k in 0..6 {
                assert!((p.matriz[k] - esperada.matriz[k]).abs() < 1e-3, "{:?} {:?}", p.matriz, esperada.matriz);
            }
            assert!(geom::contenido(&p.contorno, &p.recorte, 1e-6));
        }
    }
}

#[test]
fn un_espejo_corta_la_exportacion() {
    let mut doc = documento();
    let (pagina, det) = analizar(&doc);
    let mut col = colocaciones(&det);
    col[1].matriz = [-1.0, 0.0, 0.0, 1.0, 500.0, 0.0];
    let r = pdf_out::exportar(&mut doc, &pagina, &det, &col, 300.0, 150.0, &OpcionesSalida::default());
    assert!(r.unwrap_err().contains("espeja"));
    col[1].matriz = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
    let r = pdf_out::exportar(&mut documento(), &pagina, &det, &col, 300.0, 150.0, &OpcionesSalida::default());
    assert!(r.is_err());
}

#[test]
fn la_verificacion_detecta_cambios() {
    let (original, mut salida, _) = exportar(1.0);
    // Se cambia un byte de la imagen en la salida.
    let id = salida
        .objects
        .iter()
        .find(|(_, o)| o.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image")))
        .map(|(id, _)| *id)
        .unwrap();
    if let Ok(Object::Stream(s)) = salida.get_object_mut(id) {
        s.content[0] ^= 1;
    }
    let v = verificar_salida::verificar_salida(&original, &salida).unwrap();
    assert!(!v.ok && !v.diferencias_recursos.is_empty());
}
