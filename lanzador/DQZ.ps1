# Lanzador de DQZ: lo abre el acceso directo del escritorio.
# Vive siempre en la misma carpeta que "bin\dqz-cli.exe". Las actualizaciones
# reemplazan estos archivos; el acceso directo no cambia nunca.
# (Provisorio: lo reemplaza la app con ventana cuando esté lista.)

$ErrorActionPreference = 'Stop'
$aqui = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $aqui 'bin\dqz-cli.exe'
$Host.UI.RawUI.WindowTitle = 'DQZ'

function Preguntar([string]$texto, [string]$porDefecto) {
    $r = Read-Host "$texto [$porDefecto]"
    if ([string]::IsNullOrWhiteSpace($r)) { return $porDefecto }
    return $r.Trim()
}

function Numero([string]$texto, [string]$porDefecto, [double]$minimo) {
    while ($true) {
        $r = (Preguntar $texto $porDefecto).Replace(',', '.')
        $n = 0.0
        if ([double]::TryParse($r, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$n) -and $n -ge $minimo) {
            return $n.ToString([Globalization.CultureInfo]::InvariantCulture)
        }
        Write-Host "  Escribí un número (mínimo $minimo)." -ForegroundColor Yellow
    }
}

try {
    if (-not (Test-Path -LiteralPath $exe)) {
        throw "No encuentro el programa en $exe. Hay que reinstalar DQZ."
    }
    $version = (Get-Item -LiteralPath $exe).LastWriteTime.ToString('dd/MM/yyyy HH:mm')
    Clear-Host
    Write-Host ''
    Write-Host '  DQZ  -  acomodar piezas para sublimar' -ForegroundColor Yellow
    Write-Host "  Versión del $version" -ForegroundColor DarkGray
    Write-Host ''

    # El PDF: arrastrado sobre el acceso directo, o pegado acá.
    $pdf = $null
    if ($args.Count -gt 0) { $pdf = [string]$args[0] }
    while ($true) {
        if ([string]::IsNullOrWhiteSpace($pdf)) {
            $pdf = Read-Host '  Arrastrá acá el PDF que exportaste de CorelDRAW y apretá Enter'
        }
        $pdf = $pdf.Trim().Trim('"').Trim("'")
        if ((Test-Path -LiteralPath $pdf -PathType Leaf) -and ($pdf -like '*.pdf')) { break }
        Write-Host '  No encuentro ese PDF. Probá de nuevo.' -ForegroundColor Yellow
        $pdf = $null
    }

    Write-Host ''
    $ancho = Numero '  Ancho del recuadro en cm' '157' 10
    $sep = Numero '  Separación entre piezas en cm' '0.5' 0
    $tiempo = Numero '  Segundos de búsqueda (más tiempo, menos papel)' '60' 5
    $solo = Preguntar '  ¿Todo el PDF (1) o solo lo que está dentro del marco del pliego (2)?' '1'
    $region = if ($solo -eq '2') { 'marco' } else { 'todo' }

    $base = [IO.Path]::GetFileNameWithoutExtension($pdf)
    $salida = Join-Path (Split-Path -Parent $pdf) 'DQZ-acomodado'
    New-Item -ItemType Directory -Force -Path $salida | Out-Null
    $carpeta = Join-Path $salida $base
    $pdfSalida = Join-Path $salida "$base - acomodado.pdf"

    Write-Host ''
    Write-Host '  Acomodando... (puede tardar unos minutos con un PDF grande)' -ForegroundColor Yellow
    Write-Host ''
    & $exe acomodar $pdf --ancho $ancho --sep $sep --region $region --tiempo $tiempo --salida $carpeta --pdf $pdfSalida
    if ($LASTEXITCODE -ne 0) { throw "El acomodo terminó con error (código $LASTEXITCODE)." }

    Write-Host ''
    Write-Host '  Listo. El PDF para imprimir quedó acá:' -ForegroundColor Green
    Write-Host "  $pdfSalida"
    Start-Process explorer.exe -ArgumentList "/select,`"$pdfSalida`""
}
catch {
    Write-Host ''
    Write-Host "  No se pudo terminar: $($_.Exception.Message)" -ForegroundColor Red
    Write-Host '  Si vuelve a pasar, avisale a quien te instaló el programa.'
}
Write-Host ''
Read-Host '  Apretá Enter para cerrar' | Out-Null
