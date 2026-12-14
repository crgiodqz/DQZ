//! Content streams sintéticos; no dependen de ningún PDF externo.

use dqz_motor::pdf_in::{Caja, Pagina, Regla, TOLERANCIA_MM, Tipo, leer_documento};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

const MM: f64 = 25.4 / 72.0;

/// Documento de una página. `recursos` puede agregar XObjects al documento.
fn leer(contenido: &str, recursos: impl FnOnce(&mut Document) -> Dictionary) -> Pagina {
    let mut doc = Document::with_version("1.7");
    let recursos = recursos(&mut doc);
    let paginas = doc.new_object_id();
    let flujo = doc.add_object(Stream::new(dictionary! {}, contenido.as_bytes().to_vec()));
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
    });
    // MediaBox y Resources heredados del árbol de páginas.
    doc.objects.insert(
        paginas,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![pagina.into()],
            "Count" => 1,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 200.into()],
            "Resources" => recursos,
        }),
    );
    let catalogo = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => paginas });
    doc.trailer.set("Root", catalogo);
    leer_documento(&doc).unwrap()
}

fn simple(contenido: &str) -> Pagina {
    leer(contenido, |_| Dictionary::new())
}

fn caja_en_puntos(caja: Option<Caja>, esperada: [f64; 4]) {
    let c = caja.expect("tiene caja");
    for (real, puntos) in [c.xmin, c.ymin, c.xmax, c.ymax].into_iter().zip(esperada) {
        assert!((real - puntos * MM).abs() < 1e-6, "{c:?} != {esperada:?} pt");
    }
}

fn formulario(doc: &mut Document, contenido: &str, extra: Dictionary) -> ObjectId {
    let mut dic = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
    };
    dic.extend(&extra);
    doc.add_object(Stream::new(dic, contenido.as_bytes().to_vec()))
}

#[test]
fn pagina_y_rectangulo() {
    let p = simple("-10 -20 30 40 re S");
    assert!((p.mediabox.alto() - 200.0 * MM).abs() < 1e-9);
    let o = &p.objetos[0];
    assert_eq!(o.tipo, Tipo::Trazado { operador: "S" });
    assert!(o.tipo.traza() && o.tipo.rellena().is_none());
    assert!(o.subtrazados[0].cerrado);
    assert_eq!(o.subtrazados[0].puntos.len(), 4);
    // Sin recorte al MediaBox.
    caja_en_puntos(o.caja, [-10.0, -20.0, 20.0, 20.0]);
}

#[test]
fn ctm_anidada_y_pila() {
    let p = simple(
        "q 2 0 0 2 100 100 cm q 1 0 0 1 10 0 cm 0 0 5 5 re f Q 0 0 5 5 re f Q 0 0 5 5 re f Q",
    );
    assert_eq!(p.objetos.len(), 3);
    caja_en_puntos(p.objetos[0].caja, [120.0, 100.0, 130.0, 110.0]);
    caja_en_puntos(p.objetos[1].caja, [100.0, 100.0, 110.0, 110.0]);
    caja_en_puntos(p.objetos[2].caja, [0.0, 0.0, 5.0, 5.0]);
}

#[test]
fn abierto_cerrado_y_grosor() {
    let p = simple("3 0 0 3 0 0 cm 2 w 0 0 m 10 0 l 10 10 l S 0 0 m 10 0 l 10 10 l s 0 0 m f");
    assert_eq!(p.objetos.len(), 2);
    assert!(!p.objetos[0].subtrazados[0].cerrado);
    assert!(p.objetos[1].subtrazados[0].cerrado);
    assert!((p.objetos[0].grosor - 6.0 * MM).abs() < 1e-9);
}

#[test]
fn curvas_dentro_de_la_tolerancia() {
    // Cuarto de círculo de radio 1000 pt, y las variantes v e y.
    let p = simple(
        "1000 0 m 1000 552.2847 552.2847 1000 0 1000 c S \
         0 0 m 50 100 100 0 v S 0 0 m 50 100 100 0 y S",
    );
    let puntos = &p.objetos[0].subtrazados[0].puntos;
    assert!(puntos.len() > 10);
    for par in puntos.windows(2) {
        let medio = ((par[0].x + par[1].x) / 2.0).hypot((par[0].y + par[1].y) / 2.0);
        // El propio Bézier se aparta del círculo hasta 0,027 % del radio.
        assert!((medio - 1000.0 * MM).abs() <= TOLERANCIA_MM + 0.0003 * 1000.0 * MM);
    }
    for o in &p.objetos[1..] {
        let c = o.caja.unwrap();
        assert!((c.xmax - 100.0 * MM).abs() < 1e-6);
        assert!(c.ymax > 30.0 * MM && c.ymax < 50.0 * MM);
    }
}

#[test]
fn recortes() {
    let p = simple("q 0 0 50 50 re W n 10 10 90 90 re W* f 0 0 1 1 re f /Sh0 sh Q 0 0 1 1 re f");
    let t: Vec<_> = p.objetos.iter().map(|o| (o.tipo, o.clip)).collect();
    let f = Tipo::Trazado { operador: "f" };
    assert_eq!(
        t,
        [
            (Tipo::Clip { regla: Regla::NoCero }, None),
            // El recorte nuevo no alcanza al relleno que lo define.
            (f, Some(0)),
            (Tipo::Clip { regla: Regla::ParImpar }, Some(0)),
            (f, Some(2)),
            (Tipo::Sombreado, Some(2)),
            (f, None),
        ]
    );
    caja_en_puntos(p.objetos[4].caja, [10.0, 10.0, 50.0, 50.0]);
}

#[test]
fn form_con_matriz_y_recursos_propios() {
    let p = leer("q 2 0 0 2 0 0 cm /Fm0 Do Q 0 0 1 1 re f", |doc| {
        let imagen = doc.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1 },
            vec![0],
        ));
        let dentro = formulario(
            doc,
            "q 4 0 0 4 0 0 cm /Im0 Do Q 1 1 2 2 re f",
            dictionary! {
                "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 5.into(), 7.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => imagen } },
            },
        );
        dictionary! { "XObject" => dictionary! { "Fm0" => dentro } }
    });
    assert!(p.advertencias.is_empty(), "{:?}", p.advertencias);
    let o = &p.objetos;
    assert_eq!(o[0].tipo, Tipo::Form);
    caja_en_puntos(o[0].caja, [10.0, 14.0, 30.0, 34.0]);
    assert_eq!((o[1].tipo, o[1].padre), (Tipo::Imagen, Some(0)));
    caja_en_puntos(o[1].caja, [10.0, 14.0, 18.0, 22.0]);
    assert_eq!(o[2].padre, Some(0));
    caja_en_puntos(o[2].caja, [12.0, 16.0, 16.0, 20.0]);
    assert_eq!((o[1].operador_pagina, o[2].operador_pagina), (2, 2));
    // El estado del Form no se filtra afuera.
    assert_eq!(o[3].padre, None);
    caja_en_puntos(o[3].caja, [0.0, 0.0, 2.0, 2.0].map(|v| v / 2.0));
}

#[test]
fn form_que_se_llama_a_si_mismo() {
    let p = leer("/A Do", |doc| {
        let id = doc.new_object_id();
        let recursos = dictionary! { "XObject" => dictionary! { "A" => id } };
        let mut flujo = Stream::new(dictionary! {}, b"/A Do".to_vec());
        flujo.dict = dictionary! {
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
            "Resources" => recursos.clone(),
        };
        doc.objects.insert(id, Object::Stream(flujo));
        recursos
    });
    assert_eq!(p.objetos.len(), 2);
    assert!(!p.advertencias.is_empty());
}

#[test]
fn texto_e_imagen_en_linea() {
    let p = simple(
        "BT 14 TL 1 0 0 1 10 100 Tm (a) Tj T* [(b) -20 (c)] TJ 5 0 Td (d) ' ET \
         q 8 0 0 8 1 1 cm BI /W 1 /H 1 /BPC 8 /CS /G ID x EI Q",
    );
    assert_eq!(p.objetos.len(), 4);
    caja_en_puntos(p.objetos[0].caja, [10.0, 100.0, 10.0, 100.0]);
    caja_en_puntos(p.objetos[1].caja, [10.0, 86.0, 10.0, 86.0]);
    caja_en_puntos(p.objetos[2].caja, [15.0, 72.0, 15.0, 72.0]);
    assert_eq!(p.objetos[3].tipo, Tipo::Imagen);
    caja_en_puntos(p.objetos[3].caja, [1.0, 1.0, 9.0, 9.0]);
}

#[test]
fn operadores_desconocidos_y_basura() {
    let p = simple("1 2 xyz 0 0 1 1 re f Q Q 3 l 0 0 1 1 re f");
    assert_eq!(p.objetos.len(), 2);
    assert!(p.advertencias.is_empty());
    let p = simple("0 0 1 1 re f ) 0 0 1 1 re f");
    assert_eq!(p.objetos.len(), 1);
    assert_eq!(p.advertencias.len(), 1);
}
