//! Lo que es del programa y no de los moldes: "Actualizar" y "Revisar instalación".

use std::sync::Mutex;
use std::time::Duration;

use dqz_motor::chequeo;
use dqz_motor::config::Configuracion;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::{Estado, Ocupado, Res, config, en_hilo, error, interno};

const DESCARGAS: &str = "https://github.com/crgiodqz/DQZ/releases/latest";

/// La actualización encontrada, a la espera de "Instalar y reiniciar".
#[derive(Default)]
pub struct Pendiente(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct Nueva {
    version: String,
}

fn sin_busqueda(e: impl std::fmt::Display) -> crate::ErrorDqz {
    error("actualizar", "No pude buscar actualizaciones. Revisá la conexión a internet.", e.to_string())
}

/// `null` = ya está la última versión.
#[tauri::command]
pub async fn buscar_actualizacion(app: AppHandle) -> Res<Option<Nueva>> {
    let actualizador = app.updater_builder().timeout(Duration::from_secs(20)).build().map_err(sin_busqueda)?;
    let mut hallada = actualizador.check().await.map_err(sin_busqueda)?;
    if let Some(u) = &mut hallada {
        // El límite corto es para buscar; la descarga puede tardar más.
        u.timeout = Some(Duration::from_secs(900));
    }
    let nueva = hallada.as_ref().map(|u| Nueva { version: u.version.clone() });
    *app.state::<Pendiente>().0.lock().map_err(interno)? = hallada;
    Ok(nueva)
}

#[derive(Clone, Serialize)]
struct Avance {
    /// `null` si el servidor no dice cuánto pesa.
    fraccion: Option<f64>,
}

/// Descarga (emite `actualizacion:avance`), verifica la firma e instala. Si sale
/// bien, DQZ se cierra y el instalador lo vuelve a abrir.
#[tauri::command]
pub async fn instalar_actualizacion(app: AppHandle) -> Res<()> {
    let estado = app.state::<Estado>();
    // Ocupada mientras tanto: no se puede cerrar en medio de una exportación.
    let _o = Ocupado::tomar(&estado, "actualizando")?;
    let update = app
        .state::<Pendiente>()
        .0
        .lock()
        .map_err(interno)?
        .clone()
        .ok_or_else(|| error("actualizar", "Primero buscá la actualización.", ""))?;
    let (emisor, mut bajado) = (app.clone(), 0u64);
    update
        .download_and_install(
            move |trozo, total| {
                bajado += trozo as u64;
                let fraccion = total.filter(|t| *t > 0).map(|t| (bajado as f64 / t as f64).min(1.0));
                let _ = emisor.emit("actualizacion:avance", Avance { fraccion });
            },
            || {},
        )
        .await
        .map_err(|e| error("actualizar", "No se pudo actualizar. DQZ sigue como estaba.", e.to_string()))?;
    app.restart()
}

/// Abre en el navegador la página para bajar el instalador a mano.
#[tauri::command]
pub fn abrir_descargas() -> Res<()> {
    crate::explorador(DESCARGAS)
}

// ------------------------------------------------------ revisar instalación

#[derive(Serialize)]
struct Arreglo {
    accion: &'static str,
    texto: &'static str,
}

#[derive(Serialize)]
pub struct Punto {
    nombre: &'static str,
    ok: bool,
    texto: String,
    detalle: Option<String>,
    arreglar: Option<Arreglo>,
}

fn punto(nombre: &'static str, r: Result<String, (String, String)>, arreglar: Option<Arreglo>) -> Punto {
    match r {
        Ok(texto) => Punto { nombre, ok: true, texto, detalle: None, arreglar: None },
        Err((texto, detalle)) => Punto { nombre, ok: false, texto, detalle: Some(detalle), arreglar },
    }
}

#[tauri::command]
pub async fn revisar_instalacion(app: AppHandle) -> Res<Vec<Punto>> {
    en_hilo(move || {
        let estado = app.state::<Estado>();
        let c = config(&estado);
        let reinstalar = || Some(Arreglo { accion: "descargar", texto: "Bajar DQZ de nuevo" });

        let webview = tauri::webview_version()
            .map(|v| format!("Instalado ({v})"))
            .map_err(|e| ("Falta un componente de Windows para mostrar la ventana.".into(), e.to_string()));

        let dir_config = estado.ruta_config.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let aviso = estado.aviso_config.lock().ok().and_then(|a| a.clone());
        let configuracion = match (chequeo::carpeta_escribible(&dir_config, true), aviso) {
            (Err(e), _) => Err(("No puedo guardar la configuración.".into(), e)),
            (Ok(()), Some(a)) => Err(("El archivo de configuración está dañado.".into(), a)),
            (Ok(()), None) => Ok("Se puede guardar".into()),
        };

        let salida = match c.carpeta_salida.as_deref() {
            None => Ok("Cada PDF se guarda junto al original".into()),
            Some(dir) => chequeo::carpeta_escribible(dir.as_ref(), false)
                .map(|()| format!("Se puede guardar en {dir}"))
                .map_err(|e| (format!("No puedo guardar en {dir}."), e)),
        };

        let motor = chequeo::probar_motor()
            .map(|()| "Leyó, acomodó y exportó un PDF de prueba".into())
            .map_err(|e| ("No pudo procesar el PDF de prueba.".into(), e));

        Ok(vec![
            punto("Versión", Ok(format!("DQZ {}", env!("CARGO_PKG_VERSION"))), None),
            punto("WebView2", webview, reinstalar()),
            punto(
                "Configuración",
                configuracion,
                Some(Arreglo { accion: "restablecer_configuracion", texto: "Volver a los valores de fábrica" }),
            ),
            punto(
                "Carpeta de salida",
                salida,
                Some(Arreglo { accion: "carpeta_por_defecto", texto: "Usar la carpeta del PDF" }),
            ),
            punto("Motor", motor, reinstalar()),
        ])
    })
    .await
}

/// Aplica un arreglo de la revisión y devuelve la configuración que quedó.
#[tauri::command]
pub fn arreglar_instalacion(estado: State<'_, Estado>, accion: String) -> Res<Configuracion> {
    let nueva = match accion.as_str() {
        "carpeta_por_defecto" => Configuracion { carpeta_salida: None, ..config(&estado) },
        "restablecer_configuracion" => Configuracion::default(),
        _ => return Err(interno(format!("arreglo desconocido: {accion}"))),
    };
    crate::guardar_configuracion(estado, nueva)
}
