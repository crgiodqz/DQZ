# DQZ

Acomoda piezas de moldería (PDF exportado de CorelDRAW) para sublimar, gastando el menor largo de tela posible.

## Instalar (Windows 10 u 11 de 64 bits)

1. Bajá [`DQZ-instalar.exe`](https://github.com/crgiodqz/DQZ/releases/latest/download/DQZ-instalar.exe).
2. Abrilo. La primera vez Windows puede decir "Windows protegió tu PC" (SmartScreen, porque el instalador no tiene certificado pago): tocá **Más información → Ejecutar de todas formas**.
3. Queda el ícono **DQZ** en el escritorio y en el menú Inicio. Podés soltar un PDF sobre el ícono.

No pide permisos de administrador. Si falta WebView2 (ya viene en Windows 11), el instalador lo descarga solo.

## Actualizar

DQZ avisa cuando hay una versión nueva. En **Configuración → Actualizar → Instalar y reiniciar**. Si algo anda mal, **Configuración → Revisar instalación**.

## Publicar una versión

Compila y publica GitHub Actions (`.github/workflows/publicar.yml`), con la clave de firma guardada como secreto del repositorio. Camino normal:

1. Cambiá la versión en `Cargo.toml` (`[workspace.package]`) y hacé commit en `main`.
2. `git tag -a vX.Y.Z -m "Qué cambió"` y `git push origin main --tags`. La etiqueta tiene que coincidir con la versión de `Cargo.toml`; el mensaje de la etiqueta va como notas.

El workflow corre los tests, arma el instalador, lo firma y crea la release con `DQZ-instalar.exe` y `latest.json`. Para probarlo sin publicar: pestaña Actions, Publicar, Run workflow con "publicar" apagado (deja los archivos como artifact).

**Alternativa de emergencia** (compilar en la PC, necesita Rust y la clave local):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\publicar.ps1 -Version 0.2.0 -Notas "Qué cambió" -Publicar
```

Sin `-Publicar` solo deja el instalador y `latest.json` en `muestras\release\`. Con `-Publicar` además commitea la versión, hace `git push` y crea la release. Hace falta Rust, `cargo install tauri-cli --locked`, `gh` con sesión y la clave en `%USERPROFILE%\.dqz\actualizador.key`. Hace falta: Rust, `cargo install tauri-cli --locked`, `gh` con sesión iniciada y la clave en `%USERPROFILE%\.dqz\actualizador.key`. **Guardá una copia de esa clave en un lugar seguro**: si se pierde, las instalaciones existentes no aceptan más actualizaciones y hay que reinstalar a mano.

## Programar

```powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\DQZ-target"
cargo run -p dqz-app --release
cargo test --release
```

La interfaz se puede probar sin compilar abriendo `app/ui/index.html` servido por HTTP (usa una simulación).

Licencia CC0.
