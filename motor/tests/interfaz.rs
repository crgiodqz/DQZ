//! Pruebas de texto sobre la interfaz (app/ui): comprueban que el código
//! llama a lo que tiene que llamar, sin abrir la ventana.

const APP_CRUDO: &str = include_str!("../../app/ui/app.js");
const SONIDO_JS: &str = include_str!("../../app/ui/sonido.js");
const INDEX: &str = include_str!("../../app/ui/index.html");

fn app_js() -> String {
    APP_CRUDO.replace("\r\n", "\n")
}

#[test]
fn los_eventos_llaman_al_sonido_correcto() {
    let app = app_js();
    // Todo error mostrado suena disminuido.
    let f = app.split("function mostrarError").nth(1).unwrap();
    assert!(f[..200].contains("sonar.mal()"));
    // Éxitos: PDF leído, acomodo, exportación, actualización.
    for (ancla, sonido) in [
        ("S.fase = \"revisar\";\n    vista();\n    sonar.bien()", "bien"),
        ("if (inf.verificacion_ok) sonar.bien()", "bien"),
        ("if (nueva && !callado) sonar.bien()", "bien"),
        ("sonar.aviso(); else sonar.bien()", "bien"),
        ("S.tokenAnalisis++;\n    sonar.aviso()", "aviso"),
        ("S.avisoMaxDado = true; sonar.aviso()", "aviso"),
    ] {
        assert!(app.contains(ancla), "falta {sonido}: {ancla}");
    }
}

#[test]
fn la_casilla_silencia_y_el_modulo_es_seguro() {
    let app = app_js();
    assert!(INDEX.contains("id=\"c-sonido\"") && INDEX.contains("id=\"c-volumen\""));
    assert!(app.contains("activo: ui.sonido !== false"));
    assert!(SONIDO_JS.contains("if (!estado.activo"));
    assert!(SONIDO_JS.contains("catch (_) { return false; }"));
    // Acorde mayor (do-mi-sol), disminuido (do-mib-solb) y quinta.
    assert!(SONIDO_JS.contains("261.63, 329.63, 392.0"));
    assert!(SONIDO_JS.contains("220.0, 261.63, 311.13"));
    // Sin sonido por clic ni arrastre.
    assert!(!SONIDO_JS.contains("addEventListener") && !app.contains("onpointermove = () => sonar"));
}

#[test]
fn el_informe_de_errores_esta_conectado() {
    let app = app_js();
    // Cada error mostrado se registra, y hay botón en cada aviso y en Configuración.
    let f = app.split("function mostrarError").nth(1).unwrap();
    assert!(f[..300].contains("registrarError(e)"));
    assert!(app.contains("\"Copiar informe\""));
    assert!(app.contains("addEventListener(\"error\"") && app.contains("unhandledrejection"));
    assert!(INDEX.contains("id=\"c-informe-copiar\"") && INDEX.contains("id=\"c-informe-guardar\""));
    // Y el lado Rust: comandos y panics.
    let main = include_str!("../../app/src/main.rs");
    for c in ["registrar_error,", "armar_informe,", "guardar_informe,", "set_hook"] {
        assert!(main.contains(c), "falta {c}");
    }
}
