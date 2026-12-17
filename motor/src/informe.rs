//! Registro local de errores e informe para mandar por WhatsApp.
//!
//! Cada error se guarda como una línea JSON en un archivo de tamaño limitado
//! (se queda con lo más nuevo). Nada se envía solo: la persona copia o guarda
//! el informe y lo manda ella. El informe puede incluir el nombre del PDF,
//! nunca su contenido, y la carpeta del usuario se reemplaza por
//! `%USERPROFILE%`.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Tamaño máximo del archivo de errores.
pub const MAX_BYTES: u64 = 200 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntradaError {
    /// Fecha y hora UTC, `AAAA-MM-DD HH:MM:SS`.
    #[serde(default)]
    pub fecha: String,
    #[serde(default)]
    pub version: String,
    /// Qué estaba haciendo la app ("revisando piezas", "acomodando"...).
    #[serde(default)]
    pub hacia: String,
    #[serde(default)]
    pub codigo: String,
    #[serde(default)]
    pub mensaje: String,
    #[serde(default)]
    pub detalle: String,
}

/// Fecha UTC `AAAA-MM-DD HH:MM:SS` desde segundos Unix.
pub fn fecha_utc(segundos: u64) -> String {
    let dias = (segundos / 86_400) as i64;
    let resto = segundos % 86_400;
    // Días desde 1970-01-01 a fecha civil (algoritmo de Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", resto / 3600, resto % 3600 / 60, resto % 60)
}

pub fn ahora() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    fecha_utc(s)
}

/// Reemplaza la carpeta del usuario por `%USERPROFILE%` (con `\` o `/`, sin
/// importar mayúsculas).
pub fn sanear(texto: &str, usuario: &str) -> String {
    let usuario = usuario.trim_end_matches(['\\', '/']);
    if usuario.len() < 3 {
        return texto.to_string();
    }
    let mut salida = texto.to_string();
    for var in [usuario.to_string(), usuario.replace('\\', "/"), usuario.replace('\\', "\\\\")] {
        let (bajo, patron) = (salida.to_lowercase(), var.to_lowercase());
        // `to_lowercase` puede cambiar el largo con letras raras: solo se usa
        // si conserva los índices.
        if bajo.len() != salida.len() {
            salida = salida.replace(&var, "%USERPROFILE%");
            continue;
        }
        let mut nuevo = String::with_capacity(salida.len());
        let mut desde = 0;
        while let Some(i) = bajo[desde..].find(&patron) {
            nuevo.push_str(&salida[desde..desde + i]);
            nuevo.push_str("%USERPROFILE%");
            desde += i + patron.len();
        }
        nuevo.push_str(&salida[desde..]);
        salida = nuevo;
    }
    salida
}

/// Agrega un error al archivo y lo recorta si pasó de `max_bytes` (se queda
/// con las líneas más nuevas, hasta la mitad del máximo).
pub fn registrar(ruta: &Path, e: &EntradaError, usuario: &str, max_bytes: u64) -> std::io::Result<()> {
    let mut e = e.clone();
    for campo in [&mut e.hacia, &mut e.codigo, &mut e.mensaje, &mut e.detalle] {
        *campo = sanear(campo, usuario);
        if campo.len() > 4000 {
            let mut fin = 4000;
            while !campo.is_char_boundary(fin) {
                fin -= 1;
            }
            campo.truncate(fin);
        }
    }
    if let Some(dir) = ruta.parent() {
        fs::create_dir_all(dir)?;
    }
    let linea = serde_json::to_string(&e).map_err(std::io::Error::other)?;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(ruta)?;
    writeln!(f, "{linea}")?;
    drop(f);
    if fs::metadata(ruta)?.len() > max_bytes {
        let texto = fs::read_to_string(ruta).unwrap_or_default();
        let lineas: Vec<&str> = texto.lines().collect();
        let mut tam = 0u64;
        let mut desde = lineas.len();
        while desde > 0 && tam + lineas[desde - 1].len() as u64 + 1 <= max_bytes / 2 {
            desde -= 1;
            tam += lineas[desde].len() as u64 + 1;
        }
        let resto = lineas[desde..].join("\n") + "\n";
        fs::write(ruta, resto)?;
    }
    Ok(())
}

/// Los últimos `n` errores (del más viejo al más nuevo); ignora líneas rotas.
pub fn ultimos(ruta: &Path, n: usize) -> Vec<EntradaError> {
    let texto = fs::read_to_string(ruta).unwrap_or_default();
    let mut v: Vec<EntradaError> = texto.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let corte = v.len().saturating_sub(n);
    v.drain(..corte);
    v
}

/// Texto corto y legible para mandar por WhatsApp.
pub fn armar(version: &str, windows: &str, errores: &[EntradaError], parametros: &str, usuario: &str) -> String {
    let mut t = String::new();
    t += "Informe de DQZ\n";
    t += &format!("Versión: {version}\nWindows: {}\nFecha: {} UTC\n", sanear(windows, usuario), ahora());
    t += "\nParámetros:\n";
    t += &sanear(if parametros.trim().is_empty() { "(sin datos)" } else { parametros.trim() }, usuario);
    t += "\n\nÚltimos errores:\n";
    if errores.is_empty() {
        t += "(ninguno)\n";
    }
    for e in errores {
        t += &format!("- {} [{}] {} · {}\n", e.fecha, e.codigo, sanear(&e.mensaje, usuario), sanear(&e.hacia, usuario));
        let det = sanear(e.detalle.trim(), usuario);
        if !det.is_empty() {
            let corto: String = det.chars().take(300).collect();
            t += &format!("    {}\n", corto.replace('\n', "\n    "));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fechas() {
        assert_eq!(fecha_utc(0), "1970-01-01 00:00:00");
        assert_eq!(fecha_utc(1_797_494_000), "2026-12-17 07:53:20");
    }

    #[test]
    fn saneo_de_la_carpeta_del_usuario() {
        let u = r"C:\Users\scott";
        assert_eq!(sanear(r"C:\Users\scott\Docs\a.pdf", u), r"%USERPROFILE%\Docs\a.pdf");
        assert_eq!(sanear("c:/users/SCOTT/x y c:\\users\\scott", u), "%USERPROFILE%/x y %USERPROFILE%");
        assert_eq!(sanear("nada", u), "nada");
        assert_eq!(sanear("nada", ""), "nada");
    }

    #[test]
    fn registro_limitado_e_informe() {
        let dir = std::env::temp_dir().join(format!("dqz-informe-{}", std::process::id()));
        let ruta = dir.join("errores.jsonl");
        let u = r"C:\Users\scott";
        for i in 0..200 {
            let e = EntradaError {
                fecha: fecha_utc(1_797_494_000 + i),
                version: "0.1.1".into(),
                hacia: "acomodando".into(),
                codigo: "acomodo".into(),
                mensaje: format!("falló {i}"),
                detalle: format!(r"C:\Users\scott\Desktop\molde.pdf {}", "x".repeat(300)),
            };
            registrar(&ruta, &e, u, 8 * 1024).unwrap();
        }
        assert!(fs::metadata(&ruta).unwrap().len() <= 8 * 1024 + 1000);
        let ult = ultimos(&ruta, 3);
        assert_eq!(ult.len(), 3);
        assert_eq!(ult[2].mensaje, "falló 199");
        assert!(ult[0].detalle.contains("%USERPROFILE%") && !ult[0].detalle.contains("scott"));
        let t = armar("0.1.1", r"Windows 11 C:\Users\scott", &ult, "ancho 157 cm\nPDF C:\\Users\\scott\\a.pdf", u);
        assert!(t.contains("Versión: 0.1.1") && t.contains("falló 199") && !t.contains("scott"), "{t}");
        let _ = fs::remove_dir_all(dir);
    }
}
