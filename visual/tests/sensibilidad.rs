//! Cuánto ve la comparación en un par real (`DQZ_PDFIUM`, `DQZ_ORIGINAL`,
//! `DQZ_SALIDA`): corre cada pieza a propósito y muestra qué fracción de
//! píxeles cambia, y dónde está el residuo sin correr nada.

use std::path::PathBuf;

use dqz_motor::verificar_salida::piezas_para_comparar;

#[test]
#[ignore = "necesita un par de PDF propios"]
fn sensibilidad() {
    let var = |n: &str| PathBuf::from(std::env::var_os(n).unwrap_or_else(|| panic!("falta {n}")));
    let o = std::fs::read(var("DQZ_ORIGINAL")).unwrap();
    let s = std::fs::read(var("DQZ_SALIDA")).unwrap();
    let c = piezas_para_comparar(
        &lopdf::Document::load_mem(&o).unwrap(),
        &lopdf::Document::load_mem(&s).unwrap(),
    )
    .unwrap();
    let pdfium = dqz_visual::Pdfium::cargar(&var("DQZ_PDFIUM")).unwrap();
    let (po, ps) = (pdfium.abrir(o).unwrap(), pdfium.abrir(s).unwrap());
    let op = dqz_visual::Opciones::default();
    println!("pieza | sin cambios (dif., distancia máx. al borde) | corrida 3 mm | 10 mm | 30 mm");
    for p in &c.piezas {
        let (r, v) = dqz_visual::comparar_pieza(&po, &ps, &c, p, &op).unwrap();
        // Con `DQZ_IMAGENES=<carpeta>` guarda las vistas de las que difieren.
        if let Some(c) = std::env::var_os("DQZ_IMAGENES").map(PathBuf::from).filter(|_| r.distintos > 0) {
            std::fs::create_dir_all(&c).unwrap();
            let ruta = |que: &str| c.join(format!("pieza{:02}_{que}.png", p.pieza));
            v.original.guardar(&ruta("original")).unwrap();
            v.salida.guardar(&ruta("salida")).unwrap();
            v.diferencia().guardar(&ruta("diferencia")).unwrap();
        }
        // Distancia al contorno de los píxeles distintos, en mm.
        let caja = dqz_motor::geom::caja(&p.contorno);
        let d = v.diferencia();
        let ppm = op.dpi / 25.4;
        let lejos = d
            .rgb
            .chunks_exact(3)
            .enumerate()
            .filter(|(_, q)| *q == [230, 0, 0])
            .map(|(i, _)| {
                let punto = dqz_motor::pdf_in::Punto {
                    x: caja.xmin + ((i % d.ancho) as f64 + 0.5) / ppm,
                    y: caja.ymax - ((i / d.ancho) as f64 + 0.5) / ppm,
                };
                dqz_motor::geom::distancia_borde(punto, &p.contorno)
            })
            .fold(0.0, f64::max);
        let mut linea = format!(
            "{:>3} | {:.3} % ({lejos:.2} mm)",
            p.pieza,
            100.0 * r.fraccion(r.distintos)
        );
        for mm in [3.0, 10.0, 30.0] {
            let mut q = p.clone();
            q.matriz[4] += mm;
            let (r, _) = dqz_visual::comparar_pieza(&po, &ps, &c, &q, &op).unwrap();
            linea += &format!(" | {:.3} %{}", 100.0 * r.fraccion(r.distintos), if r.ok { " NO VE" } else { "" });
        }
        println!("{linea}");
    }
}
