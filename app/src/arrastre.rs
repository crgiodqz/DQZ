//! Arrastrar el PDF resultante hacia otros programas (Explorador, el
//! programa de impresión, un correo...).
//!
//! Tauri 2 recibe archivos soltados pero no inicia arrastres hacia afuera,
//! así que se usa OLE directamente: el Shell arma el `IDataObject` del
//! archivo (el mismo que usa el Explorador) y `DoDragDrop` lleva el arrastre.
//! Tiene que correr en el hilo de la ventana con el botón del mouse apretado.

use std::path::Path;

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK};
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize};
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};
    use windows_core::{BOOL, HRESULT, PCWSTR, implement};

    #[implement(IDropSource)]
    struct Fuente;

    impl IDropSource_Impl for Fuente_Impl {
        fn QueryContinueDrag(&self, escape: BOOL, teclas: MODIFIERKEYS_FLAGS) -> HRESULT {
            if escape.as_bool() {
                DRAGDROP_S_CANCEL
            } else if (teclas.0 & MK_LBUTTON.0) == 0 {
                DRAGDROP_S_DROP
            } else {
                S_OK
            }
        }

        fn GiveFeedback(&self, _efecto: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    pub fn arrastrar(ruta: &Path) -> Result<bool, String> {
        let ancha: Vec<u16> = ruta.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            // Ya inicializado por la ventana: devuelve S_FALSE, que no es error.
            let _ = OleInitialize(None);
            let item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(ancha.as_ptr()), None).map_err(|e| e.to_string())?;
            let datos: IDataObject = item.BindToHandler(None, &BHID_DataObject).map_err(|e| e.to_string())?;
            let fuente: IDropSource = Fuente.into();
            let mut efecto = DROPEFFECT(0);
            let r = DoDragDrop(&datos, &fuente, DROPEFFECT_COPY, &mut efecto);
            if r == DRAGDROP_S_DROP {
                Ok(efecto.0 != 0)
            } else if r == DRAGDROP_S_CANCEL {
                Ok(false)
            } else {
                Err(format!("DoDragDrop: {r:?}"))
            }
        }
    }
}

/// Arrastra `ruta` (archivo existente, ruta absoluta). `Ok(true)` si otro
/// programa lo recibió.
pub fn arrastrar(_ventana: &tauri::WebviewWindow, ruta: &Path) -> Result<bool, String> {
    let ruta = std::path::absolute(ruta).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        imp::arrastrar(&ruta)
    }
    #[cfg(not(windows))]
    {
        let _ = ruta;
        Err("arrastrar archivos solo funciona en Windows".into())
    }
}
