# Instala (o actualiza) DQZ en esta PC y deja el acceso directo del escritorio.
# Se puede correr las veces que haga falta: cierra DQZ si está abierto, reemplaza
# el programa y vuelve a escribir el acceso directo apuntando al mismo lugar.
# Soltar un PDF sobre el ícono del escritorio lo abre en DQZ.
#
#   powershell -ExecutionPolicy Bypass -File scripts\instalar-local.ps1 [-SinCompilar]

param(
    [string]$Destino = (Join-Path $env:USERPROFILE 'DQZ'),
    [switch]$SinCompilar
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

if (-not $SinCompilar) {
    $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
    if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'DQZ-target' }
    Push-Location $repo
    try {
        cargo build --release -p dqz-app
        if ($LASTEXITCODE -ne 0) { throw 'No compiló.' }
    } finally { Pop-Location }
}
$destinoExe = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$exe = Join-Path $destinoExe 'release\DQZ.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "No encuentro $exe" }

# Si DQZ está abierto, Windows no deja reemplazar el archivo: lo cerramos antes.
$abiertos = Get-Process -Name 'DQZ' -ErrorAction SilentlyContinue
if ($abiertos) {
    Write-Host 'Cerrando DQZ…'
    $abiertos | Stop-Process -Force
    $abiertos | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force -Path $Destino | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $Destino 'DQZ.exe') -Force
Copy-Item -LiteralPath (Join-Path $repo 'lanzador\dqz.ico') -Destination (Join-Path $Destino 'dqz.ico') -Force

$escritorio = [Environment]::GetFolderPath('Desktop')
$lnk = Join-Path $escritorio 'DQZ.lnk'
$sh = New-Object -ComObject WScript.Shell
$a = $sh.CreateShortcut($lnk)
$a.TargetPath = Join-Path $Destino 'DQZ.exe'
$a.Arguments = ''
$a.WorkingDirectory = $Destino
$a.IconLocation = (Join-Path $Destino 'dqz.ico') + ',0'
$a.Description = 'DQZ: acomodar piezas para sublimar'
$a.Save()

Write-Host "DQZ instalado en $Destino"
Write-Host "Acceso directo: $lnk"
