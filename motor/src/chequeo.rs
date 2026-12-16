//! "Revisar instalación": pruebas reales de que la app puede trabajar en esta PC.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use lopdf::{Document, Object, Stream, dictionary};

use crate::sesion::{self, ParametrosAcomodo};

/// Un nombre distinto por llamada, para que dos revisiones no se pisen.
fn unico() -> String {
    static N: AtomicUsize = AtomicUsize::new(0);
    format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Comprueba que se pueda crear, escribir y borrar un archivo en `dir`.
/// Con `crear`, primero crea la carpeta si no existe.
pub fn carpeta_escribible(dir: &Path, crear: bool) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{}: {e}", dir.display());
    if crear {
        fs::create_dir_all(dir).map_err(error)?;
    }
    let prueba = dir.join(format!(".dqz-prueba-{}", unico()));
    fs::write(&prueba, b"DQZ").map_err(error)?;
    fs::remove_file(&prueba).map_err(error)
}

/// PDF mínimo inventado: un marco con tres piezas rectangulares.
fn pdf_minimo() -> Result<Vec<u8>, String> {
    let contenido = "0 0 0 RG 1 w\n0 0 1100 320 re S\n1 0 0 rg\n\
                     40 40 300 220 re b\n390 40 300 220 re b\n740 40 300 220 re b\n";
    let mut doc = Document::with_version("1.7");
    let paginas = doc.new_object_id();
    let flujo = doc.add_object(Stream::new(dictionary! {}, contenido.as_bytes().to_vec()));
    let pagina = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => paginas,
        "Contents" => flujo,
        "MediaBox" => vec![0.into(), 0.into(), 1100.into(), 320.into()],
        "Resources" => dictionary! {},
    });
    doc.objects.insert(
        paginas,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![pagina.into()], "Count" => 1 }),
    );
    let catalogo = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => paginas });
    doc.trailer.set("Root", catalogo);
    let mut v = Vec::new();
    doc.save_to(&mut v).map_err(|e| e.to_string())?;
    Ok(v)
}

/// Lee, acomoda y exporta el PDF mínimo dentro de una carpeta temporal
/// (tarda alrededor de 1 s).
pub fn probar_motor() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("dqz-chequeo-{}", unico()));
    let r = probar_en(&dir);
    let _ = fs::remove_dir_all(&dir);
    r
}

fn probar_en(dir: &Path) -> Result<(), String> {
    let texto = |e: sesion::ErrorDqz| format!("{}: {} {:?}", e.codigo, e.mensaje, e.detalle);
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let entrada = dir.join("prueba.pdf");
    fs::write(&entrada, pdf_minimo()?).map_err(|e| format!("{}: {e}", entrada.display()))?;
    let an = sesion::analizar(&entrada, |_| {}).map_err(texto)?;
    let n = an.resumen().piezas.len();
    if n != 3 {
        return Err(format!("se esperaban 3 piezas y se detectaron {n}"));
    }
    let parametros: ParametrosAcomodo = serde_json::from_value(serde_json::json!({
        "piezas": null, "ancho_cm": 30.0, "separacion_cm": 0.5, "giro_grados": 90.0,
        "tiempo_s": 1.0, "largo_max_cm": null, "semilla": 0
    }))
    .map_err(|e| e.to_string())?;
    let mut ac = an.preparar(&parametros).map_err(texto)?;
    let r = ac.buscar(1.0, &AtomicBool::new(false), |_| {}).map_err(texto)?;
    if !r.verificacion.ok {
        return Err("el acomodo de prueba no pasó la verificación".into());
    }
    let inf = sesion::exportar(&an, &ac, &dir.join("salida.pdf"), None, true, |_, _| {}).map_err(texto)?;
    if !inf.verificacion_ok {
        return Err(format!("el PDF de prueba no pasó la verificación: {}", inf.errores_verificacion.join("; ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_motor_pasa_su_propia_prueba() {
        probar_motor().unwrap();
    }

    #[test]
    fn carpetas() {
        let base = std::env::temp_dir().join(format!("dqz-carpetas-{}", unico()));
        assert!(carpeta_escribible(&base, false).is_err());
        carpeta_escribible(&base, true).unwrap();
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        let _ = fs::remove_dir_all(base);
    }
}
