# ALTERNATIVA DE EMERGENCIA: el camino normal es subir una etiqueta vX.Y.Z (lo compila GitHub Actions).
# Arma el instalador de DQZ, lo firma para el actualizador y, si se pide, publica
# la versión en GitHub Releases.
#
#   powershell -ExecutionPolicy Bypass -File scripts\publicar.ps1 -Version 0.2.0 -Notas "Qué cambió"            (solo arma los archivos)
#   powershell -ExecutionPolicy Bypass -File scripts\publicar.ps1 -Version 0.2.0 -Notas "Qué cambió" -Publicar  (además publica)
#
# Necesita cargo, tauri-cli y la clave de firma en %USERPROFILE%\.dqz\actualizador.key.
# Para publicar, además, git y gh con la sesión iniciada.

param(
    [Parameter(Mandatory = $true)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory = $true)][string]$Notas,
    [switch]$Publicar
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$clave = Join-Path $env:USERPROFILE '.dqz\actualizador.key'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'DQZ-target' }
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Invoke-Paso {
    param([string]$Error1, [scriptblock]$Comando)
    & $Comando
    if ($LASTEXITCODE -ne 0) { throw $Error1 }
}

if (-not (Test-Path -LiteralPath $clave)) { throw "Falta la clave de firma: $clave" }

Push-Location $repo
try {
    $etiqueta = "v$Version"
    if ($Publicar) {
        $cambios = git status --porcelain
        if ($LASTEXITCODE -ne 0) { throw 'No pude consultar git.' }
        if ($cambios) { throw "Hay cambios sin commitear. Hacé commit antes de publicar:`n$($cambios -join "`n")" }
        $rama = git rev-parse --abbrev-ref HEAD
        if ($rama -ne 'main') { throw "Se publica desde la rama main (estás en $rama)." }
        Invoke-Paso 'gh no tiene la sesión iniciada (gh auth login).' { gh auth status | Out-Null }
        if (git ls-remote --tags origin "refs/tags/$etiqueta") { throw "La versión $etiqueta ya está publicada." }
    }

    # La versión vive en un solo lugar: el Cargo.toml del workspace.
    $cargoToml = Join-Path $repo 'Cargo.toml'
    $texto = [IO.File]::ReadAllText($cargoToml)
    $patron = [regex]'(?ms)(^\[workspace\.package\]\s*?^version\s*=\s*")[^"]*(")'
    if (-not $patron.IsMatch($texto)) { throw 'No encuentro la versión en Cargo.toml.' }
    $nuevo = $patron.Replace($texto, "`${1}$Version`${2}", 1)
    if ($nuevo -ne $texto) { [IO.File]::WriteAllText($cargoToml, $nuevo, $utf8) }

    Push-Location (Join-Path $repo 'app')
    try { Invoke-Paso 'No compiló el instalador.' { cargo tauri build } }
    finally { Pop-Location }

    $armado = Join-Path $env:CARGO_TARGET_DIR "release\bundle\nsis\DQZ_${Version}_x64-setup.exe"
    if (-not (Test-Path -LiteralPath $armado)) { throw "No encuentro $armado" }
    $salida = Join-Path $repo 'muestras\release'
    New-Item -ItemType Directory -Force -Path $salida | Out-Null
    $instalador = Join-Path $salida 'DQZ-instalar.exe'
    $firma = "$instalador.sig"
    $json = Join-Path $salida 'latest.json'
    Remove-Item -LiteralPath $instalador, $firma, $json -Force -ErrorAction SilentlyContinue
    Copy-Item -LiteralPath $armado -Destination $instalador

    # La clave no tiene contraseña: "--password=" evita que la pida por teclado.
    Invoke-Paso 'No pude firmar el instalador.' { cargo tauri signer sign "--private-key-path=$clave" '--password=' $instalador | Out-Null }
    if (-not (Test-Path -LiteralPath $firma)) { throw 'No se generó la firma.' }

    # La dirección de las descargas sale de la que consulta la app.
    $conf = [IO.File]::ReadAllText((Join-Path $repo 'app\tauri.conf.json')) | ConvertFrom-Json
    $releases = $conf.plugins.updater.endpoints[0] -replace '/latest/download/latest\.json$', ''
    $datos = [ordered]@{
        version   = $Version
        notes     = $Notas
        pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        platforms = [ordered]@{
            'windows-x86_64' = [ordered]@{
                signature = [IO.File]::ReadAllText($firma).Trim()
                url       = "$releases/download/$etiqueta/DQZ-instalar.exe"
            }
        }
    }
    [IO.File]::WriteAllText($json, ($datos | ConvertTo-Json -Depth 5), $utf8)

    Write-Host ''
    Write-Host "Instalador: $instalador ($([math]::Round((Get-Item -LiteralPath $instalador).Length / 1MB, 1)) MB)"
    Write-Host "Firma:      $firma"
    Write-Host "Manifiesto: $json"

    if (-not $Publicar) {
        Write-Host 'No se publicó nada (falta -Publicar).'
        return
    }

    # El cambio de número de versión queda en el historial y la etiqueta apunta ahí.
    if (git status --porcelain) {
        Invoke-Paso 'No pude preparar el commit.' { git add -- Cargo.toml Cargo.lock }
        Invoke-Paso 'No pude hacer el commit de la versión.' { git commit -m "Versión $Version" }
    }
    Invoke-Paso 'No pude subir los cambios (git push).' { git push origin main }
    $commit = git rev-parse HEAD
    # Las notas van por archivo: PowerShell 5.1 rompe las comillas en los argumentos.
    $archivoNotas = Join-Path $salida 'notas.md'
    [IO.File]::WriteAllText($archivoNotas, $Notas, $utf8)
    Invoke-Paso 'No pude crear la release.' {
        gh release create $etiqueta $instalador $json --target $commit --title "DQZ $Version" --notes-file $archivoNotas --latest
    }
    Write-Host "Publicada $etiqueta."
}
finally { Pop-Location }
