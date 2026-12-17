//! Configuración de la app (PLAN.md §6), guardada como JSON.
//!
//! Todo campo que falte o no se entienda toma su valor por defecto, así que un
//! archivo viejo o editado a mano nunca impide abrir la app.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tema {
    /// Carbón neutro `#1B1B1B`, con el crema solo como acento.
    Oscuro,
    /// Gris ceniza claro `#E9E9E9` (el de por defecto).
    #[default]
    Claro,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Configuracion {
    /// Separación mínima entre piezas, en cm.
    pub separacion_cm: f64,
    /// Paso de giro en grados: 0 = sin girar (por defecto), 90, o más fino (45, 15...).
    pub giro_grados: f64,
    /// Segundos de la primera búsqueda.
    pub tiempo_s: f64,
    /// Segundos que suma "Buscar más".
    pub buscar_mas_s: f64,
    /// Largo máximo del pliego en cm: si el acomodo lo supera, se avisa (no se corta).
    pub largo_max_cm: Option<f64>,
    /// `/UserUnit` del PDF de salida (por ejemplo 10) para RIPs que lo exijan; `null` = sin `/UserUnit`.
    pub userunit: Option<f64>,
    pub tema: Tema,
    /// Último ancho usado, en cm.
    pub ultimo_ancho_cm: Option<f64>,
    /// Carpeta donde se guarda el PDF acomodado; `null` = la misma del PDF original.
    pub carpeta_salida: Option<String>,
    /// Versión del formato; los archivos de la 0.1.0 no la traen (0) y se
    /// migran una sola vez: sin girar y tema claro.
    #[serde(default = "version_vieja")]
    pub version_config: u32,
}

/// Versión actual del formato de la configuración.
pub const VERSION_CONFIG: u32 = 1;

fn version_vieja() -> u32 {
    0
}

impl Default for Configuracion {
    fn default() -> Self {
        Configuracion {
            separacion_cm: 0.5,
            giro_grados: 0.0,
            tiempo_s: 60.0,
            buscar_mas_s: 120.0,
            largo_max_cm: None,
            userunit: None,
            tema: Tema::Claro,
            ultimo_ancho_cm: None,
            carpeta_salida: None,
            version_config: VERSION_CONFIG,
        }
    }
}

fn en_rango(v: f64, min: f64, max: f64) -> bool {
    v.is_finite() && v >= min && v <= max
}

impl Configuracion {
    /// Corrige los valores fuera de rango (vuelven al valor por defecto).
    pub fn normalizada(mut self) -> Self {
        let d = Configuracion::default();
        if !en_rango(self.separacion_cm, 0.0, 10.0) {
            self.separacion_cm = d.separacion_cm;
        }
        if !en_rango(self.giro_grados, 0.0, 360.0) {
            self.giro_grados = d.giro_grados;
        }
        if !en_rango(self.tiempo_s, 5.0, 3600.0) {
            self.tiempo_s = d.tiempo_s;
        }
        if !en_rango(self.buscar_mas_s, 5.0, 3600.0) {
            self.buscar_mas_s = d.buscar_mas_s;
        }
        self.largo_max_cm = self.largo_max_cm.filter(|v| en_rango(*v, 1.0, 100_000.0));
        self.userunit = self.userunit.filter(|v| en_rango(*v, 1.0, 75_000.0) && *v != 1.0);
        self.ultimo_ancho_cm = self.ultimo_ancho_cm.filter(|v| en_rango(*v, 1.0, 10_000.0));
        self.carpeta_salida = self.carpeta_salida.filter(|c| !c.trim().is_empty());
        if self.version_config < VERSION_CONFIG {
            // Migración de una sola vez desde la 0.1.0 (giro 90 y tema oscuro).
            self.giro_grados = d.giro_grados;
            self.tema = d.tema;
        }
        self.version_config = VERSION_CONFIG;
        self
    }

    /// Lee la configuración. Si el archivo no existe, da la de por defecto;
    /// si está roto, también, con un aviso.
    pub fn cargar(ruta: &Path) -> (Configuracion, Option<String>) {
        match fs::read_to_string(ruta) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Configuracion::default(), None),
            Err(e) => (Configuracion::default(), Some(format!("no se pudo leer {}: {e}", ruta.display()))),
            Ok(texto) => match serde_json::from_str::<Configuracion>(&texto) {
                Ok(c) => (c.normalizada(), None),
                Err(e) => (
                    Configuracion::default(),
                    Some(format!("configuración ilegible ({e}); se usan los valores por defecto")),
                ),
            },
        }
    }

    /// Guarda (normalizada) creando la carpeta si hace falta. Escribe en un
    /// archivo temporal y lo renombra, para no dejarlo a medias.
    pub fn guardar(&self, ruta: &Path) -> std::io::Result<Configuracion> {
        let c = self.clone().normalizada();
        if let Some(dir) = ruta.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = ruta.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(&c).map_err(std::io::Error::other)?)?;
        fs::rename(&tmp, ruta)?;
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valores_por_defecto() {
        let c = Configuracion::default();
        assert_eq!(c.separacion_cm, 0.5);
        assert_eq!(c.giro_grados, 0.0);
        assert_eq!(c.largo_max_cm, None);
        assert_eq!(c.userunit, None);
        assert_eq!(c.tema, Tema::Claro);
    }

    #[test]
    fn json_parcial_y_valores_malos() {
        let c: Configuracion =
            serde_json::from_str(r#"{"separacion_cm": -3, "tema": "claro", "userunit": 10, "otro": 1, "version_config": 1}"#).unwrap();
        let c = c.normalizada();
        assert_eq!(c.separacion_cm, 0.5);
        assert_eq!(c.tema, Tema::Claro);
        assert_eq!(c.userunit, Some(10.0));
        assert_eq!(c.tiempo_s, 60.0);
    }

    #[test]
    fn migra_una_sola_vez_desde_la_010() {
        let viejo = r#"{"giro_grados": 90, "tema": "oscuro", "separacion_cm": 1.5}"#;
        let c = serde_json::from_str::<Configuracion>(viejo).unwrap().normalizada();
        assert_eq!((c.giro_grados, c.tema, c.separacion_cm), (0.0, Tema::Claro, 1.5));
        assert_eq!(c.version_config, VERSION_CONFIG);
        // Ya migrada: lo que se elija después se respeta.
        let elegido = Configuracion { giro_grados: 90.0, tema: Tema::Oscuro, ..c };
        let otra = serde_json::from_str::<Configuracion>(&serde_json::to_string(&elegido).unwrap())
            .unwrap()
            .normalizada();
        assert_eq!((otra.giro_grados, otra.tema), (90.0, Tema::Oscuro));
    }

    #[test]
    fn guardar_y_cargar() {
        let dir = std::env::temp_dir().join(format!("dqz-config-{}", std::process::id()));
        let ruta = dir.join("config.json");
        let (c, aviso) = Configuracion::cargar(&ruta);
        assert!(aviso.is_none());
        assert_eq!(c, Configuracion::default());
        let c = Configuracion { largo_max_cm: Some(600.0), ultimo_ancho_cm: Some(157.0), ..c };
        c.guardar(&ruta).unwrap();
        assert_eq!(Configuracion::cargar(&ruta).0, c);
        fs::write(&ruta, "{roto").unwrap();
        let (c2, aviso) = Configuracion::cargar(&ruta);
        assert_eq!(c2, Configuracion::default());
        assert!(aviso.is_some());
        let _ = fs::remove_dir_all(dir);
    }
}
