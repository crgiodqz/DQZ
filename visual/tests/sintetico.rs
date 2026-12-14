//! La comparación visual detecta errores hechos a propósito en un PDF
//! sintético. Necesita pdfium: `DQZ_PDFIUM=<ruta de la biblioteca>`; sin la
//! variable no comprueba nada.

use std::path::PathBuf;

use dqz_motor::geom;
use dqz_motor::pdf_in::{self, MM_POR_PUNTO};
use dqz_motor::pdf_out::{self, Colocacion, OpcionesSalida};
use dqz_motor::piezas::{self, Opciones};
use dqz_motor::verificar_salida::{Comparables, piezas_para_comparar};
use lopdf::{Document, Object, Stream, dictionary};

/// Una L recortada con franjas, cuadrados e imagen, toda en coordenadas
/// negativas (fuera de la página).
const CONTENIDO: &str = "q
-500 -400 m -100 -400 l -100 -250 l -350 -250 l -350 -100 l -500 -100 l h W n
0.2 0.2 0.8 rg -500 -400 400 300 re f
0 1 0 rg -500 -370 400 40 re -500 -290 400 40 re -500 -210 400 40 re f
1 0 0 rg -450 -390 30 280 re -200 -390 50 100 re f
q 80 0 0 60 -330 -380 cm /Im0 Do Q
Q
0 0 0 RG 0.5 w
-500 -400 m -100 -400 l -100 -250 l -350 -250 l -350 -100 l -500 -100 l h S
";

fn documento() -> Document {
    let mut doc = Document::with_version("1.7");
    let imagen = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB",
        },
        vec![255, 255, 0, 0, 255, 255, 255, 0, 255, 90, 90, 90],
    ));
    let paginas = doc.new_object_id();
    let flujo = doc.add_object(Stream::new(dictionary! {}, CONTENIDO.as_bytes().to_vec()));
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => imagen } },
    });
    doc.objects.insert(
        paginas,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![pagina.into()], "Count" => 1 }),
    );
    let catalogo = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => paginas });
    doc.trailer.set("Root", catalogo);
    doc
}

/// Cuatro copias de la pieza, una por cada giro, en fila.
fn exportar() -> Document {
    let mut doc = documento();
    let pagina = pdf_in::leer_documento(&doc).unwrap();
    let det = piezas::detectar(&pagina, &Opciones::default());
    assert_eq!(det.piezas.len(), 1, "{:?}", det.descartes);
    let lado = 400.0 * MM_POR_PUNTO + 10.0;
    let col: Vec<Colocacion> = (0..4)
        .map(|i| {
            let g = geom::giro(90.0 * i as f64);
            let c = geom::caja(&geom::transformar(&g, &det.piezas[0].contorno));
            let t = geom::traslacion(5.0 + i as f64 * lado - c.xmin, 5.0 - c.ymin);
            Colocacion { pieza: 0, matriz: geom::luego(g, t) }
        })
        .collect();
    let op = OpcionesSalida::default();
    pdf_out::exportar(&mut doc, &pagina, &det, &col, 4.0 * lado, lado, &op).unwrap();
    doc
}

fn bytes(mut doc: Document) -> Vec<u8> {
    let mut b = Vec::new();
    doc.save_to(&mut b).unwrap();
    b
}

/// Reemplaza texto en el contenido del Form de la primera pieza.
fn cambiar_forma(doc: &mut Document, de: &str, a: &str) {
    for o in doc.objects.values_mut() {
        let Object::Stream(s) = o else { continue };
        if s.dict.get(pdf_out::CLAVE_PIEZA.as_bytes()).is_err() {
            continue;
        }
        let datos = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
        let texto = String::from_utf8(datos).unwrap();
        assert!(texto.contains(de), "{texto}");
        s.dict.remove(b"Filter");
        s.set_content(texto.replace(de, a).into_bytes());
        return;
    }
    panic!("no hay ningún Form de pieza");
}

#[test]
fn detecta_errores_a_proposito() {
    let Some(dll) = std::env::var_os("DQZ_PDFIUM").map(PathBuf::from) else {
        eprintln!("sin DQZ_PDFIUM: no se comprueba");
        return;
    };
    let pdfium = dqz_visual::Pdfium::cargar(&dll).unwrap();
    let original = documento();
    let salida = exportar();
    let buena: Comparables = piezas_para_comparar(&original, &salida).unwrap();
    let pag_o = pdfium.abrir(bytes(original)).unwrap();
    let op = dqz_visual::Opciones::default();
    // Cuántas piezas fallan y la peor fracción de píxeles distintos.
    let correr = |doc: Document, c: &Comparables| {
        let pag = pdfium.abrir(bytes(doc)).unwrap();
        let r = dqz_visual::comparar(&pag_o, &pag, c, &op, |_, _| Ok(())).unwrap();
        assert!(r.iter().all(|r| r.contenido_original > r.pixeles / 2), "{r:?}");
        let peor = r.iter().map(|r| r.fraccion(r.distintos)).fold(0.0, f64::max);
        (r.iter().filter(|r| !r.ok).count(), peor)
    };

    let (malas, peor) = correr(salida.clone(), &buena);
    assert_eq!(malas, 0, "peor {peor}");

    // Una pieza corrida 3 mm.
    let mut corrida = buena.clone();
    corrida.piezas[1].matriz[4] += 3.0;
    let (malas, peor) = correr(salida.clone(), &corrida);
    assert!(malas == 1 && peor > 0.01, "corrida: {malas} {peor}");

    // Un giro equivocado: la matriz de la pieza 2 con 90 grados de más.
    let mut girada = buena.clone();
    let c = geom::caja(&girada.piezas[2].contorno);
    let (x, y) = ((c.xmin + c.xmax) / 2.0, (c.ymin + c.ymax) / 2.0);
    girada.piezas[2].matriz = geom::luego(
        geom::luego(geom::luego(geom::traslacion(-x, -y), geom::giro(90.0)), geom::traslacion(x, y)),
        girada.piezas[2].matriz,
    );
    assert_eq!(correr(salida.clone(), &girada).0, 1);

    // Un color cambiado en el Form de una pieza.
    let mut color = salida.clone();
    cambiar_forma(&mut color, "0 1 0 rg", "0 0.8 0 rg");
    let (malas, peor) = correr(color, &buena);
    assert!(malas == 1 && peor > 0.01, "color: {malas} {peor}");

    // Un detalle que falta.
    let mut falta = salida;
    cambiar_forma(&mut falta, "/Im0 Do", "");
    assert_eq!(correr(falta, &buena).0, 1);
}
