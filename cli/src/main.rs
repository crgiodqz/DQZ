use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use dqz_motor::acomodo::{self, Acomodo, OpcionesAcomodo};
use dqz_motor::geom;
use dqz_motor::pdf_in::{self, Caja, Objeto, Pagina, Tipo};
use dqz_motor::piezas::{self, Deteccion, Opciones, Pieza};
use dqz_motor::{dibujo, verificar};

const USO: &str = "uso:
  dqz-cli analizar <pdf> [--json salida.json]
  dqz-cli acomodar <pdf> --ancho <cm> --sep <cm> --salida <carpeta>
          [--region todo|marco] [--giro <grados>] [--tiempo <s>]
          [--semilla <n>] [--corridas <n>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match args.as_slice() {
        ["analizar", pdf] => analizar(Path::new(pdf), None),
        ["analizar", pdf, "--json", salida] => analizar(Path::new(pdf), Some(Path::new(salida))),
        ["acomodar", pdf, resto @ ..] => match OpcionesCli::leer(resto) {
            Ok(op) => acomodar(Path::new(pdf), &op),
            Err(e) => {
                eprintln!("{e}\n{USO}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("{USO}");
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Resultado = Result<bool, Box<dyn std::error::Error>>;

fn analizar(pdf: &Path, json: Option<&Path>) -> Resultado {
    let inicio = Instant::now();
    let doc = lopdf::Document::load(pdf)?;
    let carga = inicio.elapsed();
    let inicio = Instant::now();
    let pagina = pdf_in::leer_documento(&doc)?;
    let lectura = inicio.elapsed();

    informar(&pagina);
    println!("tiempo: carga {carga:.2?}, interpretación {lectura:.2?}");

    let inicio = Instant::now();
    let op = Opciones::default();
    let det = piezas::detectar(&pagina, &op);
    println!("detección ({:.2?}):", inicio.elapsed());
    informar_deteccion(&det, &op);

    if let Some(salida) = json {
        let mut archivo = BufWriter::new(File::create(salida)?);
        serde_json::to_writer(&mut archivo, &pagina)?;
        archivo.flush()?;
    }
    Ok(true)
}

fn informar(pagina: &Pagina) {
    let m = pagina.mediabox;
    println!("página: {:.1} x {:.1} mm", m.ancho(), m.alto());

    let mut cuenta: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for o in &pagina.objetos {
        let nombre = match o.tipo {
            Tipo::Trazado { operador } => format!("trazado {operador}"),
            Tipo::Clip { .. } => "clip".into(),
            Tipo::Imagen => "imagen".into(),
            Tipo::Sombreado => "sombreado".into(),
            Tipo::Texto => "texto".into(),
            Tipo::Form => "form".into(),
        };
        let c = cuenta.entry(nombre).or_default();
        c.0 += 1;
        c.1 += usize::from(o.padre.is_none());
    }
    println!("objetos: {} (total / en el nivel de página)", pagina.objetos.len());
    for (nombre, (total, nivel_pagina)) in cuenta {
        println!("  {nombre:<12} {total:>6} / {nivel_pagina}");
    }

    let caja = |filtro: fn(&Objeto) -> bool| {
        pagina
            .objetos
            .iter()
            .filter(|o| filtro(o))
            .filter_map(|o| o.caja)
            .reduce(|a, b| a.union(&b))
    };
    imprimir_caja("caja total", caja(|_| true));
    imprimir_caja(
        "caja sin texto ni Forms",
        caja(|o| !matches!(o.tipo, Tipo::Texto | Tipo::Form)),
    );
    for a in &pagina.advertencias {
        println!("advertencia: {a}");
    }
}

fn imprimir_caja(titulo: &str, caja: Option<Caja>) {
    match caja {
        Some(c) => println!(
            "{titulo}: x {:.1} a {:.1}, y {:.1} a {:.1} mm",
            c.xmin, c.xmax, c.ymin, c.ymax
        ),
        None => println!("{titulo}: vacía"),
    }
}

fn informar_deteccion(det: &Deteccion, op: &Opciones) {
    let area: f64 = det.piezas.iter().map(|p| p.area).sum();
    println!("  piezas: {} ({:.3} m²)", det.piezas.len(), area / 1e6);
    for (i, m) in det.marcos.iter().enumerate() {
        let dentro: Vec<&Pieza> = det.piezas.iter().filter(|p| p.marco == Some(i)).collect();
        println!(
            "  marco {i}: {:.0} x {:.0} mm en x {:.0}, y {:.0}; {} piezas adentro ({:.3} m²)",
            m.caja.ancho(),
            m.caja.alto(),
            m.caja.xmin,
            m.caja.ymin,
            dentro.len(),
            dentro.iter().map(|p| p.area).sum::<f64>() / 1e6
        );
    }
    let mut motivos: BTreeMap<String, usize> = BTreeMap::new();
    for d in &det.descartes {
        *motivos.entry(format!("{:?}", d.motivo)).or_default() += 1;
    }
    println!("  descartes: {motivos:?}");
    for d in det.dudosos() {
        println!(
            "  DUDOSO ({:?}): {:.0} x {:.0} mm en x {:.0}, y {:.0} (objetos {:?})",
            d.motivo,
            d.caja.ancho(),
            d.caja.alto(),
            d.caja.xmin,
            d.caja.ymin,
            d.objetos
        );
    }
    let (grupos, _) = piezas::agrupar(&det.piezas, op);
    println!("  tipos de pieza: {}", grupos.len());
    for g in &grupos {
        println!(
            "    {} × {} (desvío {:.2} mm)",
            g.miembros.len(),
            g.nombre,
            g.desvio
        );
    }
}

struct OpcionesCli {
    ancho_cm: f64,
    sep_cm: f64,
    salida: PathBuf,
    marco: bool,
    giro: f64,
    tiempo: f64,
    semilla: u64,
    corridas: usize,
}

impl OpcionesCli {
    fn leer(args: &[&str]) -> Result<Self, String> {
        let mut op = OpcionesCli {
            ancho_cm: f64::NAN,
            sep_cm: 1.0,
            salida: PathBuf::new(),
            marco: false,
            giro: 90.0,
            tiempo: 60.0,
            semilla: 0,
            corridas: 1,
        };
        let mut i = 0;
        while i < args.len() {
            let valor = args.get(i + 1).copied().ok_or(format!("falta el valor de {}", args[i]))?;
            let num = |v: &str| v.replace(',', ".").parse::<f64>().map_err(|_| format!("número inválido: {v}"));
            match args[i] {
                "--ancho" => op.ancho_cm = num(valor)?,
                "--sep" => op.sep_cm = num(valor)?,
                "--salida" => op.salida = PathBuf::from(valor),
                "--region" => {
                    op.marco = match valor {
                        "marco" => true,
                        "todo" => false,
                        _ => return Err(format!("región desconocida: {valor}")),
                    }
                }
                "--giro" => op.giro = num(valor)?,
                "--tiempo" => op.tiempo = num(valor)?,
                "--semilla" => op.semilla = valor.parse().map_err(|_| format!("semilla inválida: {valor}"))?,
                "--corridas" => op.corridas = valor.parse().map_err(|_| format!("corridas inválidas: {valor}"))?,
                otro => return Err(format!("opción desconocida: {otro}")),
            }
            i += 2;
        }
        if !(op.ancho_cm > 0.0) {
            return Err("falta --ancho".into());
        }
        if op.salida.as_os_str().is_empty() {
            return Err("falta --salida".into());
        }
        if !(op.sep_cm >= 0.0 && op.tiempo > 0.0 && op.giro >= 0.0 && op.giro <= 360.0) {
            return Err("valores fuera de rango".into());
        }
        Ok(op)
    }
}

fn acomodar(pdf: &Path, cli: &OpcionesCli) -> Resultado {
    let inicio = Instant::now();
    let pagina = pdf_in::leer_pdf(pdf)?;
    let op = Opciones::default();
    let det = piezas::detectar(&pagina, &op);
    println!("lectura y detección: {:.2?}", inicio.elapsed());

    let elegidas: Vec<Pieza> = if cli.marco {
        let m = piezas::marco_principal(&det).ok_or("no hay ningún marco en el PDF")?;
        let c = det.marcos[m].caja;
        println!(
            "región: marco {m} ({:.0} x {:.0} mm en x {:.0}, y {:.0})",
            c.ancho(),
            c.alto(),
            c.xmin,
            c.ymin
        );
        det.piezas.iter().filter(|p| p.marco == Some(m)).cloned().collect()
    } else {
        det.piezas.clone()
    };
    let (grupos, a_ref) = piezas::agrupar(&elegidas, &op);
    let formas: Vec<_> = grupos
        .iter()
        .map(|g| piezas::forma_para_acomodar(&elegidas, g, &op))
        .collect();
    let area: f64 = elegidas.iter().map(|p| p.area).sum();
    println!(
        "piezas: {} ({:.4} m²), tipos: {}",
        elegidas.len(),
        area / 1e6,
        grupos
            .iter()
            .map(|g| format!("{}×{}", g.miembros.len(), g.nombre))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let puntos: usize = formas.iter().map(Vec::len).sum();
    println!("puntos de las formas de acomodo: {puntos} en {} tipos", formas.len());

    let opa = OpcionesAcomodo {
        ancho: cli.ancho_cm * 10.0,
        separacion: cli.sep_cm * 10.0,
        giro: cli.giro,
        tiempo: Duration::from_secs_f64(cli.tiempo),
        semilla: cli.semilla,
        corridas: cli.corridas,
        progreso: true,
    };
    println!(
        "acomodando a {:.0} mm de ancho, separación {:.1} mm, giro {}°, {} corrida(s) de {} s...",
        opa.ancho, opa.separacion, opa.giro, opa.corridas, cli.tiempo
    );
    let inicio = Instant::now();
    let ac = acomodo::acomodar(&elegidas, &grupos, &a_ref, &formas, &opa)?;
    println!("búsqueda: {:.1?}", inicio.elapsed());

    let contornos: Vec<&[pdf_in::Punto]> = ac
        .ubicaciones
        .iter()
        .map(|u| &elegidas[u.pieza].contorno[..])
        .collect();
    let matrices: Vec<geom::Matriz> = ac.ubicaciones.iter().map(|u| u.matriz).collect();
    let v = verificar::verificar(&contornos, &matrices, ac.ancho, ac.separacion, 0.1);

    fs::create_dir_all(&cli.salida)?;
    let mut reporte = String::new();
    reporte += &format!("motor: {}\n", ac.motor);
    reporte += &format!(
        "piezas: {} ({:.4} m²); tipos: {}\n",
        elegidas.len(),
        area / 1e6,
        grupos
            .iter()
            .map(|g| format!("{}×{}", g.miembros.len(), g.nombre))
            .collect::<Vec<_>>()
            .join(", ")
    );
    reporte += &format!(
        "ancho {:.0} mm, separación {:.1} mm, giro {}°, tiempo {} s por corrida\n",
        ac.ancho, ac.separacion, ac.giro, ac.tiempo_por_corrida_s
    );
    for c in &ac.corridas {
        reporte += &format!(
            "  corrida semilla {}: largo {:.1} mm ({:.0} s)\n",
            c.semilla, c.largo, c.segundos
        );
    }
    reporte += &format!(
        "LARGO: {:.1} mm (semilla {}), aprovechamiento {:.1} %\n",
        ac.largo,
        ac.semilla,
        100.0 * ac.aprovechamiento
    );
    reporte += &format!(
        "verificación sobre contornos reales: {}\n",
        if v.ok { "OK" } else { "FALLA" }
    );
    reporte += &format!(
        "  superposiciones: {} {:?}\n",
        v.superposiciones.len(),
        v.superposiciones
    );
    reporte += &format!(
        "  separación mínima medida: {:.3} mm entre piezas {:?} (pedida {:.1}, tolerancia 0,1)\n",
        v.separacion_minima,
        v.par_minimo.map(|(a, b)| (ac.ubicaciones[a].pieza, ac.ubicaciones[b].pieza)),
        ac.separacion
    );
    reporte += &format!(
        "  ancho: x de {:.3} a {:.3} mm (ancho {:.0}) {}\n",
        v.caja.xmin,
        v.caja.xmax,
        ac.ancho,
        if v.ancho_ok { "OK" } else { "FALLA" }
    );
    reporte += &format!(
        "  matrices rígidas con determinante +1 (sin espejo): {}\n",
        if v.rigidas_ok { "OK" } else { "FALLA" }
    );
    let mut descartes: BTreeMap<String, usize> = BTreeMap::new();
    for d in &det.descartes {
        *descartes.entry(format!("{:?}", d.motivo)).or_default() += 1;
    }
    reporte += &format!(
        "detección en todo el PDF: {} piezas; descartes {descartes:?}; dudosos {}\n",
        det.piezas.len(),
        det.dudosos().count()
    );
    print!("{reporte}");

    fs::write(cli.salida.join("reporte.txt"), &reporte)?;
    let json = serde_json::json!({
        "pdf": pdf.file_name().map(|n| n.to_string_lossy().into_owned()),
        "acomodo": &ac,
        "grupos": &grupos,
        "piezas": elegidas.iter().map(|p| serde_json::json!({
            "id": p.id, "area": p.area, "caja": p.caja, "grosor": p.grosor,
            "objetos": p.objetos, "puntos": p.contorno.len(),
        })).collect::<Vec<_>>(),
        "verificacion": &v,
    });
    fs::write(cli.salida.join("acomodo.json"), serde_json::to_string_pretty(&json)?)?;
    dibujar(&cli.salida.join("acomodo.png"), &ac, &elegidas)?;
    println!("salida: {}", cli.salida.display());
    Ok(v.ok)
}

fn dibujar(ruta: &Path, ac: &Acomodo, piezas: &[Pieza]) -> Result<(), String> {
    let dibujadas: Vec<_> = ac
        .ubicaciones
        .iter()
        .map(|u| {
            (
                geom::transformar(&u.matriz, &piezas[u.pieza].contorno),
                u.grupo,
                u.pieza,
            )
        })
        .collect();
    dibujo::dibujar_pliego(ruta, ac.ancho, ac.largo, &dibujadas, 0.5)
}
