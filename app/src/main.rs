//! DQZ con ventana (Tauri 2). La interfaz (HTML/CSS/JS en `ui/`) habla con
//! estos comandos y eventos; el contrato está en `app/CONTRATO.md`.
//!
//! Todo lo pesado (leer el PDF, acomodar, exportar) corre en hilos aparte:
//! la ventana nunca se congela. El análisis y la búsqueda quedan en memoria
//! entre pasos, así "buscar más" y "exportar" no repiten trabajo.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod arrastre;
mod programa;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dqz_motor::config::Configuracion;
use dqz_motor::informe::{self, EntradaError};
use dqz_motor::sesion::{
    self, Acomodador, Analisis, AvanceVista, ErrorDqz, InformeExportacion, ParametrosAcomodo, Resumen, ResultadoVista,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

/// Estado de la app, compartido entre comandos.
struct Estado {
    analisis: Mutex<Option<Arc<Analisis>>>,
    /// La búsqueda actual. Mientras se busca o se exporta se saca de acá.
    acomodador: Mutex<Option<Acomodador>>,
    cancelar: Arc<AtomicBool>,
    /// Hay una tarea pesada en curso (analizar, acomodar o exportar).
    ocupado: AtomicBool,
    /// Qué tarea: "analizando", "acomodando" o "exportando".
    tarea: Mutex<Option<&'static str>>,
    /// PDF recibido por la línea de comandos (acceso directo).
    ruta_inicial: Mutex<Option<String>>,
    ruta_config: PathBuf,
    config: Mutex<Configuracion>,
    aviso_config: Mutex<Option<String>>,
    /// Archivo local con los últimos errores (para el informe).
    ruta_errores: PathBuf,
}

type Res<T> = Result<T, ErrorDqz>;

fn error(codigo: &str, mensaje: &str, detalle: impl Into<String>) -> ErrorDqz {
    ErrorDqz::nuevo(codigo, mensaje, detalle)
}

fn interno(e: impl std::fmt::Display) -> ErrorDqz {
    error("interno", "Algo salió mal adentro del programa.", e.to_string())
}

/// Marca la app como ocupada mientras vive; se libera aunque haya pánico.
struct Ocupado<'a>(&'a Estado);

impl<'a> Ocupado<'a> {
    fn tomar(e: &'a Estado, tarea: &'static str) -> Res<Self> {
        if e.ocupado.swap(true, Ordering::AcqRel) {
            let actual = e.tarea.lock().ok().and_then(|t| *t).unwrap_or("trabajando");
            return Err(error(
                "ocupado",
                "Estoy terminando otra tarea. Esperá a que termine o cancelala.",
                actual,
            ));
        }
        if let Ok(mut t) = e.tarea.lock() {
            *t = Some(tarea);
        }
        Ok(Ocupado(e))
    }
}

impl Drop for Ocupado<'_> {
    fn drop(&mut self) {
        if let Ok(mut t) = self.0.tarea.lock() {
            *t = None;
        }
        self.0.ocupado.store(false, Ordering::Release);
    }
}

/// Corre `f` en un hilo aparte (no en el de la ventana ni en el de tokio).
async fn en_hilo<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(interno)?
}

fn config(e: &Estado) -> Configuracion {
    e.config.lock().map(|c| c.clone()).unwrap_or_default()
}

// ----------------------------------------------------------------- archivos

/// PDF pasado por la línea de comandos (una sola vez; después da `null`).
#[tauri::command]
fn ruta_inicial(estado: State<'_, Estado>) -> Option<String> {
    estado.ruta_inicial.lock().ok().and_then(|mut r| r.take())
}

/// Diálogo "Abrir" de Windows, filtrado a PDF. `null` si se cancela.
#[tauri::command]
async fn elegir_pdf(app: AppHandle) -> Res<Option<String>> {
    en_hilo(move || {
        Ok(app
            .dialog()
            .file()
            .set_title("Abrir el PDF exportado de Corel")
            .add_filter("PDF", &["pdf"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
            .map(|p| p.display().to_string()))
    })
    .await
}

/// Diálogo "Guardar como" para el PDF de salida. `null` si se cancela.
#[tauri::command]
async fn elegir_destino(app: AppHandle, sugerida: Option<String>) -> Res<Option<String>> {
    en_hilo(move || {
        let mut d = app.dialog().file().set_title("Guardar el PDF acomodado").add_filter("PDF", &["pdf"]);
        if let Some(s) = sugerida.as_deref().map(Path::new) {
            if let Some(dir) = s.parent() {
                d = d.set_directory(dir);
            }
            if let Some(n) = s.file_name() {
                d = d.set_file_name(n.to_string_lossy());
            }
        }
        Ok(d.blocking_save_file().and_then(|f| f.into_path().ok()).map(|p| {
            if p.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
                p.with_extension("pdf").display().to_string()
            } else {
                p.display().to_string()
            }
        }))
    })
    .await
}

/// Diálogo para elegir una carpeta. `null` si se cancela.
#[tauri::command]
async fn elegir_carpeta(app: AppHandle) -> Res<Option<String>> {
    en_hilo(move || {
        Ok(app
            .dialog()
            .file()
            .set_title("Carpeta para los PDF acomodados")
            .blocking_pick_folder()
            .and_then(|f| f.into_path().ok())
            .map(|p| p.display().to_string()))
    })
    .await
}

/// Abre el Explorador con el archivo seleccionado.
#[tauri::command]
fn mostrar_en_carpeta(ruta: String) -> Res<()> {
    let p = PathBuf::from(&ruta);
    if !p.exists() {
        return Err(error("archivo_no_encontrado", "No encuentro ese archivo.", ruta));
    }
    explorador(&format!("/select,\"{}\"", p.display()))
}

/// Abre una carpeta (o la carpeta de un archivo) en el Explorador.
#[tauri::command]
fn abrir_carpeta(ruta: String) -> Res<()> {
    let mut p = PathBuf::from(&ruta);
    if p.is_file() {
        p.pop();
    }
    if !p.is_dir() {
        return Err(error("archivo_no_encontrado", "No encuentro esa carpeta.", ruta));
    }
    explorador(&format!("\"{}\"", p.display()))
}

fn explorador(argumento: &str) -> Res<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(argumento)
            .spawn()
            .map(|_| ())
            .map_err(|e| error("explorador", "No pude abrir el Explorador.", e.to_string()))
    }
    #[cfg(not(windows))]
    {
        let _ = argumento;
        Err(error("explorador", "Solo funciona en Windows.", ""))
    }
}

/// Empieza a arrastrar el archivo hacia otro programa (hay que llamarlo con
/// el botón del mouse apretado, en `mousedown`/`dragstart`). Devuelve
/// "soltado" o "cancelado".
#[tauri::command]
async fn arrastrar_archivo(app: AppHandle, ruta: String) -> Res<String> {
    let p = PathBuf::from(&ruta);
    if !p.is_file() {
        return Err(error("archivo_no_encontrado", "No encuentro ese archivo.", ruta));
    }
    let ventana = app
        .get_webview_window("principal")
        .ok_or_else(|| interno("no está la ventana principal"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let v = ventana.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(arrastre::arrastrar(&v, &p));
    })
    .map_err(interno)?;
    en_hilo(move || {
        rx.recv()
            .map_err(interno)?
            .map(|soltado| if soltado { "soltado".into() } else { "cancelado".into() })
            .map_err(|e| error("arrastre", "No se pudo arrastrar el archivo.", e))
    })
    .await
}

// ----------------------------------------------------------------- análisis

#[derive(Clone, Serialize)]
struct EtapaAnalisis {
    etapa: String,
}

/// Lee y analiza el PDF. Emite `analisis:etapa`. Borra el acomodo anterior.
#[tauri::command]
async fn analizar(app: AppHandle, ruta: String) -> Res<Resumen> {
    en_hilo(move || {
        let estado = app.state::<Estado>();
        let _o = Ocupado::tomar(&estado, "analizando")?;
        let ruta = PathBuf::from(ruta.trim().trim_matches('"'));
        // `cancelar` sirve también para dejar de analizar (Esc o Cancelar en la carga).
        estado.cancelar.store(false, Ordering::Relaxed);
        let an = sesion::analizar_cancelable(&ruta, &estado.cancelar, |e| {
            let _ = app.emit("analisis:etapa", EtapaAnalisis { etapa: e.into() });
        })?;
        let resumen = an.resumen().clone();
        *estado.acomodador.lock().map_err(interno)? = None;
        *estado.analisis.lock().map_err(interno)? = Some(Arc::new(an));
        Ok(resumen)
    })
    .await
}

fn analisis(e: &Estado) -> Res<Arc<Analisis>> {
    e.analisis
        .lock()
        .map_err(interno)?
        .clone()
        .ok_or_else(|| error("sin_analisis", "Primero abrí un PDF.", ""))
}

// ------------------------------------------------------------------ acomodo

/// Busca con avance en vivo (`acomodo:avance`). `nuevo` = empezar de cero
/// con `parametros`; si no, seguir la búsqueda guardada ("buscar más").
fn buscar(app: AppHandle, parametros: Option<ParametrosAcomodo>, segundos: f64) -> Res<ResultadoVista> {
    let estado = app.state::<Estado>();
    let _o = Ocupado::tomar(&estado, "acomodando")?;
    let an = analisis(&estado)?;
    let mut ac = match &parametros {
        Some(p) => an.preparar(p)?,
        None => estado
            .acomodador
            .lock()
            .map_err(interno)?
            .take()
            .ok_or_else(|| error("sin_resultado", "Primero acomodá las piezas.", ""))?,
    };
    estado.cancelar.store(false, Ordering::Relaxed);
    let cancelar = estado.cancelar.clone();
    let r = ac.buscar(segundos, &cancelar, |a: &AvanceVista| {
        let _ = app.emit("acomodo:avance", a);
    });
    // Si se cambió de PDF mientras tanto no se guarda (no puede pasar: está ocupado).
    let mismo = estado.analisis.lock().map_err(interno)?.as_ref().is_some_and(|x| Arc::ptr_eq(x, &an));
    if mismo && (r.is_ok() || ac.resultado().is_some()) {
        *estado.acomodador.lock().map_err(interno)? = Some(ac);
    }
    if r.is_ok() {
        if let Some(p) = &parametros {
            let mut c = estado.config.lock().map_err(interno)?;
            if c.ultimo_ancho_cm != Some(p.ancho_cm) {
                c.ultimo_ancho_cm = Some(p.ancho_cm);
                let _ = c.guardar(&estado.ruta_config);
            }
        }
    }
    r
}

/// Acomoda las piezas tildadas desde cero.
#[tauri::command]
async fn acomodar(app: AppHandle, parametros: ParametrosAcomodo) -> Res<ResultadoVista> {
    let segundos = parametros.tiempo_s;
    en_hilo(move || buscar(app, Some(parametros), segundos)).await
}

/// Sigue buscando desde el mejor resultado. `segundos` = `null` usa el de la configuración.
#[tauri::command]
async fn buscar_mas(app: AppHandle, segundos: Option<f64>) -> Res<ResultadoVista> {
    let s = segundos.unwrap_or_else(|| config(&app.state::<Estado>()).buscar_mas_s);
    en_hilo(move || buscar(app, None, s)).await
}

/// Corta la búsqueda en curso: `acomodar`/`buscar_mas` terminan enseguida
/// con el mejor resultado hasta ahora y `cancelado: true`.
#[tauri::command]
fn cancelar(estado: State<'_, Estado>) {
    estado.cancelar.store(true, Ordering::Relaxed);
}

// ----------------------------------------------------------------- exportar

#[derive(Serialize)]
struct Sugerida {
    ruta: String,
    existe: bool,
}

/// Ruta por defecto del PDF de salida y si ya existe.
#[tauri::command]
fn ruta_sugerida(estado: State<'_, Estado>) -> Res<Sugerida> {
    let an = analisis(&estado)?;
    let c = config(&estado);
    let r = an.ruta_sugerida(c.carpeta_salida.as_deref().map(Path::new));
    Ok(Sugerida { existe: r.exists(), ruta: r.display().to_string() })
}

#[derive(Clone, Serialize)]
struct EtapaExportar {
    etapa: String,
    fraccion: f64,
}

/// Escribe el PDF acomodado (`ruta` = `null` usa la sugerida). Emite `exportar:avance`.
#[tauri::command]
async fn exportar(app: AppHandle, ruta: Option<String>, sobrescribir: Option<bool>) -> Res<InformeExportacion> {
    en_hilo(move || {
        let estado = app.state::<Estado>();
        let _o = Ocupado::tomar(&estado, "exportando")?;
        let an = analisis(&estado)?;
        let c = config(&estado);
        let destino = match ruta {
            Some(r) if !r.trim().is_empty() => PathBuf::from(r.trim()),
            _ => an.ruta_sugerida(c.carpeta_salida.as_deref().map(Path::new)),
        };
        let guard = estado.acomodador.lock().map_err(interno)?;
        let ac = guard
            .as_ref()
            .ok_or_else(|| error("sin_resultado", "Primero acomodá las piezas.", ""))?;
        sesion::exportar(&an, ac, &destino, c.userunit, sobrescribir.unwrap_or(false), |e, f| {
            let _ = app.emit("exportar:avance", EtapaExportar { etapa: e.into(), fraccion: f });
        })
    })
    .await
}

// ------------------------------------------------------------ configuración

#[derive(Serialize)]
struct ConfigVista {
    configuracion: Configuracion,
    ruta: String,
    /// Si el archivo estaba roto (se usaron los valores por defecto).
    aviso: Option<String>,
}

#[tauri::command]
fn leer_configuracion(estado: State<'_, Estado>) -> ConfigVista {
    ConfigVista {
        configuracion: config(&estado),
        ruta: estado.ruta_config.display().to_string(),
        aviso: estado.aviso_config.lock().ok().and_then(|a| a.clone()),
    }
}

/// Guarda la configuración y devuelve la que quedó (con valores corregidos).
#[tauri::command]
fn guardar_configuracion(estado: State<'_, Estado>, configuracion: Configuracion) -> Res<Configuracion> {
    let c = configuracion.guardar(&estado.ruta_config).map_err(|e| {
        error(
            "configuracion",
            "No pude guardar la configuración.",
            format!("{}: {e}", estado.ruta_config.display()),
        )
    })?;
    *estado.config.lock().map_err(interno)? = c.clone();
    if let Ok(mut a) = estado.aviso_config.lock() {
        *a = None;
    }
    Ok(c)
}

// ------------------------------------------------------------------ informe

fn usuario() -> String {
    std::env::var("USERPROFILE").unwrap_or_default()
}

fn version_windows() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(o) = std::process::Command::new("cmd").args(["/C", "ver"]).creation_flags(0x0800_0000).output() {
            let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !t.is_empty() {
                return t;
            }
        }
    }
    std::env::consts::OS.to_string()
}

/// La interfaz avisa de un error (mostrado o no capturado) para dejarlo en el archivo local.
#[tauri::command]
fn registrar_error(estado: State<'_, Estado>, entrada: EntradaError) {
    let e = EntradaError { fecha: informe::ahora(), version: env!("CARGO_PKG_VERSION").into(), ..entrada };
    let _ = informe::registrar(&estado.ruta_errores, &e, &usuario(), informe::MAX_BYTES);
}

/// Texto del informe (versión, Windows, últimos errores y parámetros). No envía nada.
#[tauri::command]
fn armar_informe(estado: State<'_, Estado>, parametros: Option<String>) -> String {
    let errores = informe::ultimos(&estado.ruta_errores, 8);
    informe::armar(
        env!("CARGO_PKG_VERSION"),
        &version_windows(),
        &errores,
        &parametros.unwrap_or_default(),
        &usuario(),
    )
}

/// Guarda el informe como .txt donde elija la persona. `null` si cancela.
#[tauri::command]
async fn guardar_informe(app: AppHandle, texto: String) -> Res<Option<String>> {
    en_hilo(move || {
        let d = app.dialog().file().set_title("Guardar el informe").set_file_name("Informe DQZ.txt").add_filter("Texto", &["txt"]);
        let Some(p) = d.blocking_save_file().and_then(|f| f.into_path().ok()) else {
            return Ok(None);
        };
        let p = if p.extension().is_none() { p.with_extension("txt") } else { p };
        std::fs::write(&p, texto).map_err(|e| error("guardar", "No pude guardar el informe.", format!("{}: {e}", p.display())))?;
        Ok(Some(p.display().to_string()))
    })
    .await
}

// ------------------------------------------------------------------- estado

#[derive(Serialize)]
struct EstadoVista {
    version: &'static str,
    motor: &'static str,
    /// Tarea en curso: "analizando", "acomodando", "exportando" o `null`.
    tarea: Option<&'static str>,
    analisis: Option<Resumen>,
    resultado: Option<ResultadoVista>,
}

/// Todo el estado (para recargar la interfaz sin perder nada).
#[tauri::command]
fn estado(estado: State<'_, Estado>) -> EstadoVista {
    EstadoVista {
        version: env!("CARGO_PKG_VERSION"),
        motor: sesion::motor(),
        tarea: estado.tarea.lock().ok().and_then(|t| *t),
        analisis: estado.analisis.lock().ok().and_then(|a| a.as_ref().map(|a| a.resumen().clone())),
        resultado: estado
            .acomodador
            .try_lock()
            .ok()
            .and_then(|a| a.as_ref().and_then(|a| a.resultado().cloned())),
    }
}

// ---------------------------------------------------------------------- main

#[derive(Clone, Serialize)]
struct Soltado {
    /// Primer PDF soltado, o `null` si no había ninguno.
    ruta: Option<String>,
    rutas: Vec<String>,
}

/// Primer argumento que no es una opción: el PDF del acceso directo.
fn pdf_de_argumentos() -> Option<String> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .find(|p| !p.to_string_lossy().starts_with('-'))
        .map(|p| std::fs::canonicalize(&p).map(|c| dunce(c)).unwrap_or(p).display().to_string())
}

/// `canonicalize` en Windows devuelve `\\?\C:\...`; se saca el prefijo.
fn dunce(p: PathBuf) -> PathBuf {
    let s = p.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(r) if !r.starts_with("UNC") => PathBuf::from(r),
        _ => p,
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(programa::Pendiente::default())
        .setup(|app| {
            let dir = app.path().app_config_dir().unwrap_or_else(|_| std::env::temp_dir().join("DQZ"));
            let ruta_config = dir.join("configuracion.json");
            let (config, aviso) = Configuracion::cargar(&ruta_config);
            let ruta_errores = dir.join("errores.jsonl");
            // Los panics de Rust también quedan en el registro.
            let para_panic = ruta_errores.clone();
            let anterior = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let e = EntradaError {
                    fecha: informe::ahora(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    hacia: "en el motor".into(),
                    codigo: "panic".into(),
                    mensaje: "Falla interna del programa.".into(),
                    detalle: info.to_string(),
                };
                let _ = informe::registrar(&para_panic, &e, &usuario(), informe::MAX_BYTES);
                anterior(info);
            }));
            app.manage(Estado {
                analisis: Mutex::new(None),
                acomodador: Mutex::new(None),
                cancelar: Arc::new(AtomicBool::new(false)),
                ocupado: AtomicBool::new(false),
                tarea: Mutex::new(None),
                ruta_inicial: Mutex::new(pdf_de_argumentos()),
                ruta_config,
                config: Mutex::new(config),
                aviso_config: Mutex::new(aviso),
                ruta_errores,
            });
            Ok(())
        })
        .on_window_event(|ventana, evento| {
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = evento {
                let rutas: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                let ruta = paths
                    .iter()
                    .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
                    .map(|p| p.display().to_string());
                let _ = ventana.emit("archivo:soltado", Soltado { ruta, rutas });
            }
        })
        .invoke_handler(tauri::generate_handler![
            ruta_inicial,
            elegir_pdf,
            elegir_destino,
            elegir_carpeta,
            mostrar_en_carpeta,
            abrir_carpeta,
            arrastrar_archivo,
            analizar,
            acomodar,
            buscar_mas,
            cancelar,
            ruta_sugerida,
            exportar,
            leer_configuracion,
            guardar_configuracion,
            registrar_error,
            armar_informe,
            guardar_informe,
            estado,
            programa::buscar_actualizacion,
            programa::instalar_actualizacion,
            programa::abrir_descargas,
            programa::revisar_instalacion,
            programa::arreglar_instalacion,
        ])
        .run(tauri::generate_context!())
        .expect("no se pudo abrir la ventana de DQZ");
}
