//! API de alto nivel para la app (`dqz_motor::sesion`), sin ventana.
//!
//! Con un PDF sintético siempre; con el PDF real solo si la variable de
//! entorno `DQZ_PDF_REAL` apunta a él (el PDF es privado y no va al repo).
//! `DQZ_SALIDA` elige la carpeta de salida del PDF real (si no, la temporal).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dqz_motor::sesion::{self, Acomodador, Analisis, ParametrosAcomodo};
use lopdf::{Document, Object, Stream, dictionary};

fn es_send_sync<T: Send + Sync>() {}

#[test]
fn los_estados_se_pueden_compartir_entre_hilos() {
    es_send_sync::<Analisis>();
    es_send_sync::<Acomodador>();
}

/// Página de 1700 x 1000 pt: un marco trazado con dos rectángulos adentro y
/// seis L afuera (relleno + trazo).
fn pdf_sintetico() -> Vec<u8> {
    let mut contenido = String::from("0 0 0 RG 1 w\n0 0 1000 400 re S\n1 0 0 rg\n");
    contenido += "50 50 300 200 re b\n400 50 300 200 re b\n0 0 1 rg\n";
    for i in 0..6 {
        let (x, y) = (50.0 + 260.0 * i as f64, 500.0);
        contenido += &format!(
            "{x} {y} m {} {y} l {} {} l {} {} l {} {} l {x} {} l h b\n",
            x + 240.0,
            x + 240.0,
            y + 120.0,
            x + 120.0,
            y + 120.0,
            x + 120.0,
            y + 300.0,
            y + 300.0
        );
    }
    let mut doc = Document::with_version("1.7");
    let paginas = doc.new_object_id();
    let flujo = doc.add_object(Stream::new(dictionary! {}, contenido.into_bytes()));
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
        "MediaBox" => vec![0.into(), 0.into(), 1700.into(), 1000.into()],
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

fn carpeta_temporal(nombre: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dqz-{nombre}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn errores_de_apertura() {
    let dir = carpeta_temporal("errores");
    let e = sesion::analizar(&dir.join("no-existe.pdf"), |_| {}).err().unwrap();
    assert_eq!(e.codigo, "archivo_no_encontrado");
    let txt = dir.join("texto.pdf");
    std::fs::write(&txt, "hola").unwrap();
    assert_eq!(sesion::analizar(&txt, |_| {}).err().unwrap().codigo, "no_es_pdf");
    let roto = dir.join("roto.pdf");
    std::fs::write(&roto, "%PDF-1.7\nbasura").unwrap();
    assert_eq!(sesion::analizar(&roto, |_| {}).err().unwrap().codigo, "pdf_ilegible");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn analizar_acomodar_cancelar_buscar_mas_y_exportar() {
    let dir = carpeta_temporal("sesion");
    let pdf = dir.join("moldes.pdf");
    std::fs::write(&pdf, pdf_sintetico()).unwrap();

    let mut etapas = Vec::new();
    let an = sesion::analizar(&pdf, |e| etapas.push(e.to_string())).unwrap();
    assert_eq!(etapas, ["leyendo", "interpretando", "detectando"]);
    let r = an.resumen();
    assert_eq!(r.piezas.len(), 8, "{:?}", r.descartes);
    assert_eq!(r.marcos.len(), 1);
    assert_eq!(r.marco_principal, Some(0));
    assert_eq!(r.ancho_sugerido_cm, Some(35.3));
    assert_eq!(r.grupos.len(), 2);
    let etiquetas: Vec<&str> = r.grupos.iter().map(|g| g.etiqueta.as_str()).collect();
    assert!(etiquetas.contains(&"2 × 11×7") && etiquetas.contains(&"6 × 8×11"), "{etiquetas:?}");
    assert!(r.descartes.iter().any(|d| d.motivo == "marco" && !d.contorno.is_empty()));
    for p in &r.piezas {
        assert!(p.contorno.len() >= 4);
    }
    assert!(serde_json::to_string(r).is_ok());

    // Validaciones.
    let malo = ParametrosAcomodo { ancho_cm: -1.0, ..Default::default() };
    assert_eq!(an.preparar(&malo).err().unwrap().codigo, "parametros");
    let nada = ParametrosAcomodo { ancho_cm: 50.0, piezas: Some(vec![]), ..Default::default() };
    assert_eq!(an.preparar(&nada).err().unwrap().codigo, "nada_elegido");
    let angosto = ParametrosAcomodo { ancho_cm: 5.0, ..Default::default() };
    assert_eq!(an.preparar(&angosto).err().unwrap().codigo, "pieza_no_entra");

    // Sin las dos piezas del marco y con largo máximo chico.
    let sin_marco: Vec<usize> = r.piezas.iter().filter(|p| p.marco.is_none()).map(|p| p.id).collect();
    let p = ParametrosAcomodo {
        piezas: Some(sin_marco.clone()),
        ancho_cm: 30.0,
        separacion_cm: 0.5,
        tiempo_s: 30.0,
        largo_max_cm: Some(10.0),
        ..Default::default()
    };
    let mut ac = an.preparar(&p).unwrap();
    assert_eq!(ac.piezas(), &sin_marco[..]);

    // Cancelación: se corta al primer aviso de mejora.
    let cancelar = AtomicBool::new(false);
    let mut largos = Vec::new();
    let inicio = Instant::now();
    let mut cancelado_en = None;
    let res = ac
        .buscar(30.0, &cancelar, |a| {
            if let Some(l) = a.largo_mm {
                assert_eq!(a.ubicaciones.as_ref().unwrap().len(), 6);
                largos.push(l);
                if cancelado_en.is_none() {
                    cancelado_en = Some(Instant::now());
                    cancelar.store(true, Ordering::Relaxed);
                }
            }
        })
        .unwrap();
    assert!(res.cancelado);
    assert!(cancelado_en.unwrap().elapsed() < Duration::from_secs(3), "tardó en cancelar");
    assert!(inicio.elapsed() < Duration::from_secs(10));
    assert_eq!(res.ubicaciones.len(), 6);
    assert!(res.verificacion.ok, "{:?}", res.verificacion);
    assert!(res.supera_largo_max && !res.avisos.is_empty());
    assert!(largos.windows(2).all(|w| w[1] < w[0]));
    let primero = res.largo_mm;

    // Buscar más: sigue desde el mejor y nunca empeora.
    cancelar.store(false, Ordering::Relaxed);
    let res2 = ac.buscar(3.0, &cancelar, |_| {}).unwrap();
    assert!(!res2.cancelado);
    assert_eq!(res2.busquedas, 2);
    assert!(res2.largo_mm <= primero + 1e-9, "{} > {primero}", res2.largo_mm);
    assert!(res2.verificacion.ok);
    for u in &res2.ubicaciones {
        assert!(sin_marco.contains(&u.pieza));
        assert_eq!(u.grupo, r.piezas[u.pieza].grupo);
    }

    // Exportar.
    let destino = an.ruta_sugerida(None);
    assert_eq!(destino.file_name().unwrap(), "moldes - acomodado.pdf");
    let mut vistas = Vec::new();
    let inf = sesion::exportar(&an, &ac, &destino, None, false, |e, _| vistas.push(e.to_string())).unwrap();
    assert_eq!(vistas, ["preparando", "armando", "guardando", "verificando", "listo"]);
    assert!(inf.verificacion_ok, "{:?}", inf.errores_verificacion);
    assert!(inf.bytes > 0 && destino.exists());
    assert!((inf.largo_mm - res2.largo_mm).abs() < 1e-9);
    let e = sesion::exportar(&an, &ac, &destino, None, false, |_, _| {}).err().unwrap();
    assert_eq!(e.codigo, "ya_existe");
    let inf = sesion::exportar(&an, &ac, &destino, Some(10.0), true, |_, _| {}).unwrap();
    assert_eq!(inf.userunit, Some(10.0));
    assert!(inf.verificacion_ok, "{:?}", inf.errores_verificacion);
    let e = sesion::exportar(&an, &ac, &pdf, None, true, |_, _| {}).err().unwrap();
    assert_eq!(e.codigo, "destino_invalido");
    let sin_tmp = std::fs::read_dir(&dir).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().ends_with(".dqz-tmp"));
    assert!(sin_tmp);
    let _ = std::fs::remove_dir_all(dir);
}

/// Punta a punta con el PDF real y la región del marco: ~5800 mm a 10 mm de
/// separación (180 s daban 5795-5849 mm; con 60 s se acepta hasta 6300).
#[test]
fn pdf_real_de_punta_a_punta() {
    let Some(ruta) = std::env::var_os("DQZ_PDF_REAL").map(PathBuf::from) else {
        eprintln!("DQZ_PDF_REAL no está definida: se saltea la prueba con el PDF real");
        return;
    };
    let inicio = Instant::now();
    let an = Arc::new(sesion::analizar(&ruta, |_| {}).unwrap());
    let t_analisis = inicio.elapsed();
    let r = an.resumen();
    eprintln!("análisis: {t_analisis:.2?}, {} piezas, {} grupos", r.piezas.len(), r.grupos.len());
    assert_eq!(r.piezas.len(), 88);
    assert_eq!(r.dudosos, 0);
    assert!(t_analisis < Duration::from_secs(3));
    let m = r.marco_principal.unwrap();
    assert_eq!(r.ancho_sugerido_cm, Some(157.0));
    let del_marco: Vec<usize> = r.piezas.iter().filter(|p| p.marco == Some(m)).map(|p| p.id).collect();
    assert_eq!(del_marco.len(), 32);

    // Cancelación en otro hilo, como en la app.
    let p = ParametrosAcomodo {
        piezas: Some(del_marco.clone()),
        ancho_cm: 157.0,
        separacion_cm: 1.0,
        tiempo_s: 60.0,
        semilla: 2,
        ..Default::default()
    };
    let cancelar = Arc::new(AtomicBool::new(false));
    {
        let mut ac = an.preparar(&p).unwrap();
        let c = cancelar.clone();
        let hilo = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            c.store(true, Ordering::Relaxed);
            Instant::now()
        });
        let res = ac.buscar(60.0, &cancelar, |_| {}).unwrap();
        let fin = Instant::now();
        let pedido = hilo.join().unwrap();
        eprintln!("cancelado: {:.0} mm, {:.2?} después de pedirlo", res.largo_mm, fin - pedido);
        assert!(res.cancelado && res.verificacion.ok);
        assert!(fin - pedido < Duration::from_secs(3));
    }
    cancelar.store(false, Ordering::Relaxed);

    let mut ac = an.preparar(&p).unwrap();
    let avances = Arc::new(Mutex::new(Vec::new()));
    let a2 = avances.clone();
    let res = ac
        .buscar(60.0, &cancelar, move |a| {
            if let (Some(l), Some(u)) = (a.largo_mm, &a.ubicaciones) {
                a2.lock().unwrap().push((a.segundos, l, u.len()));
            }
        })
        .unwrap();
    let avances = avances.lock().unwrap().clone();
    eprintln!(
        "60 s: {:.1} mm ({:.1} %), {} mejoras en vivo (primera a {:.1} s: {:.0} mm)",
        res.largo_mm,
        100.0 * res.aprovechamiento,
        avances.len(),
        avances[0].0,
        avances[0].1
    );
    assert!(avances.len() >= 5);
    assert!(avances.iter().all(|a| a.2 == 32));
    assert!(avances.windows(2).all(|w| w[1].1 < w[0].1));
    assert!((avances.last().unwrap().1 - res.largo_mm).abs() < 1e-9);
    assert!(res.verificacion.ok, "{:?}", res.verificacion);
    assert!(res.verificacion.separacion_minima_mm >= 9.9);
    assert!(res.largo_mm > 4860.0 && res.largo_mm < 6300.0, "largo {}", res.largo_mm);

    let res2 = ac.buscar(20.0, &cancelar, |_| {}).unwrap();
    eprintln!("buscar más 20 s: {:.1} mm", res2.largo_mm);
    assert!(res2.largo_mm <= res.largo_mm + 1e-9);

    let dir = std::env::var_os("DQZ_SALIDA").map(PathBuf::from).unwrap_or_else(|| carpeta_temporal("real"));
    let destino = dir.join("api - acomodado.pdf");
    let t = Instant::now();
    let inf = sesion::exportar(&an, &ac, &destino, None, true, |_, _| {}).unwrap();
    eprintln!("exportar: {:.1} MB en {:.2?}, verificación {}", inf.bytes as f64 / 1e6, t.elapsed(), inf.verificacion_ok);
    assert!(inf.verificacion_ok, "{:?}", inf.errores_verificacion);
    if std::env::var_os("DQZ_SALIDA").is_none() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Con "No girar" cada pieza queda exactamente con la orientación del PDF.
#[test]
fn sin_girar_las_piezas_quedan_derechas() {
    let dir = carpeta_temporal("sin-girar");
    let pdf = dir.join("moldes.pdf");
    std::fs::write(&pdf, pdf_sintetico()).unwrap();
    let an = sesion::analizar(&pdf, |_| {}).unwrap();
    let r = an.resumen();
    let ids: Vec<usize> = r.piezas.iter().filter(|p| p.marco.is_none()).map(|p| p.id).collect();
    let p = ParametrosAcomodo {
        piezas: Some(ids),
        ancho_cm: 30.0,
        separacion_cm: 0.5,
        giro_grados: 0.0,
        tiempo_s: 3.0,
        ..Default::default()
    };
    let mut ac = an.preparar(&p).unwrap();
    let res = ac.buscar(3.0, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(res.ubicaciones.len(), 6);
    for u in &res.ubicaciones {
        let m = u.matriz;
        assert!((m[0] - 1.0).abs() < 1e-6 && m[1].abs() < 1e-6 && m[2].abs() < 1e-6 && (m[3] - 1.0).abs() < 1e-6, "{m:?}");
        assert!(u.giro.abs() < 1e-6 || (u.giro - 360.0).abs() < 1e-6);
    }
    assert!(res.verificacion.ok);
    let _ = std::fs::remove_dir_all(dir);
}
