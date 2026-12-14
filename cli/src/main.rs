use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use dqz_motor::acomodo::{self, Acomodo, OpcionesAcomodo};
use dqz_motor::geom;
use dqz_motor::pdf_in::{self, Caja, Objeto, Pagina, Tipo};
use dqz_motor::pdf_out::{self, Colocacion, OpcionesSalida};
use dqz_motor::piezas::{self, Deteccion, Opciones, Pieza};
use dqz_motor::verificar_salida::{self, VerificacionSalida};
use dqz_motor::{dibujo, verificar};

const USO: &str = "uso:
  dqz-cli analizar <pdf> [--json salida.json]
  dqz-cli acomodar <pdf> --ancho <cm> --sep <cm> --salida <carpeta>
          [--region todo|marco] [--giro <grados>] [--tiempo <s>]
          [--semilla <n>] [--corridas <n>] [--pdf <salida.pdf>] [--userunit <n>]
  dqz-cli exportar <pdf> --acomodo <acomodo.json> --salida <salida.pdf> [--userunit <n>]
  dqz-cli verificar <original.pdf> <salida.pdf> [--json informe.json]
  dqz-cli comparar <original.pdf> <salida.pdf> --pdfium <pdfium.dll>
          [--imagenes <carpeta>] [--vista <pliego.png>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match args.as_slice() {
        ["analizar", pdf] => analizar(Path::new(pdf), None),
        ["analizar", pdf, "--json", salida] => analizar(Path::new(pdf), Some(Path::new(salida))),
        ["exportar", pdf, resto @ ..] => match OpcionesExportar::leer(resto) {
            Ok(op) => exportar_desde_json(Path::new(pdf), &op),
            Err(e) => {
                eprintln!("{e}\n{USO}");
                return ExitCode::from(2);
            }
        },
        ["verificar", original, salida] => verificar_cli(Path::new(original), Path::new(salida), None),
        ["verificar", original, salida, "--json", j] => {
            verificar_cli(Path::new(original), Path::new(salida), Some(Path::new(j)))
        }
        ["comparar", original, salida, resto @ ..] => match OpcionesComparar::leer(resto) {
            Ok(op) => comparar(Path::new(original), Path::new(salida), &op),
            Err(e) => {
                eprintln!("{e}\n{USO}");
                return ExitCode::from(2);
            }
        },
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
    pdf: Option<PathBuf>,
    unidad: f64,
}

fn leer_unidad(v: &str) -> Result<f64, String> {
    let u = v.replace(',', ".").parse::<f64>().map_err(|_| format!("UserUnit inválida: {v}"))?;
    if !(u > 0.0 && u <= 75_000.0) {
        return Err(format!("UserUnit fuera de rango: {v}"));
    }
    Ok(u)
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
            pdf: None,
            unidad: 1.0,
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
                "--pdf" => op.pdf = Some(PathBuf::from(valor)),
                "--userunit" => op.unidad = leer_unidad(valor)?,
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
    let huella = verificar_salida::huella_archivo(pdf)?;
    let doc = lopdf::Document::load(pdf)?;
    let pagina = pdf_in::leer_documento(&doc)?;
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
        "huella": huella,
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
    let mut ok = v.ok;
    if let Some(destino) = &cli.pdf {
        let colocaciones: Vec<Colocacion> = ac
            .ubicaciones
            .iter()
            .map(|u| Colocacion { pieza: elegidas[u.pieza].id, matriz: u.matriz })
            .collect();
        ok &= exportar_pdf(doc, &pagina, &det, &colocaciones, ac.ancho, ac.largo, cli.unidad, destino)?;
    }
    Ok(ok)
}

struct OpcionesExportar {
    acomodo: PathBuf,
    salida: PathBuf,
    unidad: f64,
}

impl OpcionesExportar {
    fn leer(args: &[&str]) -> Result<Self, String> {
        let mut op = OpcionesExportar { acomodo: PathBuf::new(), salida: PathBuf::new(), unidad: 1.0 };
        let mut i = 0;
        while i < args.len() {
            let valor = args.get(i + 1).copied().ok_or(format!("falta el valor de {}", args[i]))?;
            match args[i] {
                "--acomodo" => op.acomodo = PathBuf::from(valor),
                "--salida" => op.salida = PathBuf::from(valor),
                "--userunit" => op.unidad = leer_unidad(valor)?,
                otro => return Err(format!("opción desconocida: {otro}")),
            }
            i += 2;
        }
        if op.acomodo.as_os_str().is_empty() || op.salida.as_os_str().is_empty() {
            return Err("faltan --acomodo o --salida".into());
        }
        Ok(op)
    }
}

/// Reexporta un acomodo guardado. Comprueba que el JSON sea de este PDF: la
/// huella del archivo (si el JSON la tiene) y que cada pieza ubicada exista
/// en la detección con la misma área, caja y cantidad de puntos.
fn exportar_desde_json(pdf: &Path, op: &OpcionesExportar) -> Resultado {
    let inicio = Instant::now();
    let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(&op.acomodo)?)?;
    let ac: Acomodo = serde_json::from_value(json["acomodo"].clone())
        .map_err(|e| format!("el JSON no tiene un acomodo válido: {e}"))?;
    let piezas_json = json["piezas"].as_array().ok_or("el JSON no tiene la lista de piezas")?;
    match json["huella"].as_str() {
        Some(h) => {
            if h != verificar_salida::huella_archivo(pdf)? {
                return Err("el acomodo es de otro PDF (la huella SHA-256 no coincide)".into());
            }
            println!("huella del PDF: coincide");
        }
        None => println!("el JSON no tiene huella del PDF: se valida solo por las piezas"),
    }
    if let Some(nombre) = json["pdf"].as_str() {
        if pdf.file_name().is_some_and(|n| n.to_string_lossy() != nombre) {
            println!("aviso: el JSON se hizo con «{nombre}»");
        }
    }
    let doc = lopdf::Document::load(pdf)?;
    let pagina = pdf_in::leer_documento(&doc)?;
    let det = piezas::detectar(&pagina, &Opciones::default());
    let mut colocaciones = Vec::with_capacity(ac.ubicaciones.len());
    for u in &ac.ubicaciones {
        let pj = piezas_json.get(u.pieza).ok_or("ubicación de una pieza que no está en el JSON")?;
        let id = pj["id"].as_u64().ok_or("pieza sin id en el JSON")? as usize;
        let p = det
            .piezas
            .get(id)
            .ok_or(format!("el acomodo no corresponde a este PDF: falta la pieza {id}"))?;
        let area = pj["area"].as_f64().unwrap_or(f64::NAN);
        let caja: Option<Caja> = serde_json::from_value(pj["caja"].clone()).ok();
        let puntos = pj["puntos"].as_u64().unwrap_or(0) as usize;
        let misma_caja = caja.is_some_and(|c| {
            (c.xmin - p.caja.xmin).abs() < 1e-3
                && (c.ymin - p.caja.ymin).abs() < 1e-3
                && (c.xmax - p.caja.xmax).abs() < 1e-3
                && (c.ymax - p.caja.ymax).abs() < 1e-3
        });
        if !((area - p.area).abs() <= 1e-6 * p.area && misma_caja && puntos == p.contorno.len()) {
            return Err(format!("el acomodo no corresponde a este PDF: la pieza {id} es distinta").into());
        }
        colocaciones.push(Colocacion { pieza: id, matriz: u.matriz });
    }
    println!(
        "acomodo: {} piezas, {:.1} x {:.1} mm; lectura y validación {:.2?}",
        colocaciones.len(),
        ac.ancho,
        ac.largo,
        inicio.elapsed()
    );
    exportar_pdf(doc, &pagina, &det, &colocaciones, ac.ancho, ac.largo, op.unidad, &op.salida)
}

/// Escribe el PDF, lo vuelve a abrir y lo verifica contra el original.
#[allow(clippy::too_many_arguments)]
fn exportar_pdf(
    mut doc: lopdf::Document,
    pagina: &Pagina,
    det: &Deteccion,
    colocaciones: &[Colocacion],
    ancho: f64,
    largo: f64,
    unidad: f64,
    destino: &Path,
) -> Result<bool, Box<dyn std::error::Error>> {
    let inicio = Instant::now();
    let original = doc.clone();
    let op = OpcionesSalida { unidad, ..Default::default() };
    let inf = pdf_out::exportar(&mut doc, pagina, det, colocaciones, ancho, largo, &op)?;
    pdf_out::guardar(&mut doc, destino)?;
    drop(doc);
    let tiempo = inicio.elapsed();
    let tam = fs::metadata(destino)?.len();
    println!(
        "PDF: {} ({:.1} MB) en {tiempo:.2?}; página {:.1} x {:.1} mm{}",
        destino.display(),
        tam as f64 / 1e6,
        ancho,
        largo,
        if unidad != 1.0 { format!(", /UserUnit {unidad}") } else { String::new() }
    );
    println!(
        "  operaciones: original {}, por pieza {}–{} (total {}); bloques abiertos {}, hojas mezcladas {}, recortes que pintan ajeno {}",
        inf.operaciones_original,
        inf.operaciones_por_pieza.iter().min().unwrap_or(&0),
        inf.operaciones_por_pieza.iter().max().unwrap_or(&0),
        inf.operaciones_por_pieza.iter().sum::<usize>(),
        inf.bloques_abiertos,
        inf.hojas_mezcladas,
        inf.recortes_que_pintan_ajeno
    );
    println!(
        "  objetos pintados: {} con dueño, {} sin dueño (no salen); recursos {:?}",
        inf.objetos_con_dueno, inf.objetos_sin_dueno, inf.recursos
    );
    for a in &inf.advertencias {
        println!("  aviso: {a}");
    }

    let inicio = Instant::now();
    let salida = lopdf::Document::load(destino)?;
    let v = verificar_salida::verificar_salida(&original, &salida)?;
    informar_verificacion(&v);
    println!("verificación: {:.2?}", inicio.elapsed());
    Ok(v.ok)
}

fn verificar_cli(original: &Path, salida: &Path, json: Option<&Path>) -> Resultado {
    let inicio = Instant::now();
    let o = lopdf::Document::load(original)?;
    let s = lopdf::Document::load(salida)?;
    let v = verificar_salida::verificar_salida(&o, &s)?;
    informar_verificacion(&v);
    if let Some(j) = json {
        let comparables = verificar_salida::piezas_para_comparar(&o, &s)?;
        let todo = serde_json::json!({ "verificacion": &v, "comparables": &comparables });
        fs::write(j, serde_json::to_string_pretty(&todo)?)?;
    }
    println!("tiempo: {:.2?}", inicio.elapsed());
    Ok(v.ok)
}

struct OpcionesComparar {
    pdfium: PathBuf,
    imagenes: Option<PathBuf>,
    vista: Option<PathBuf>,
}

impl OpcionesComparar {
    fn leer(args: &[&str]) -> Result<Self, String> {
        let mut op = OpcionesComparar { pdfium: PathBuf::new(), imagenes: None, vista: None };
        let mut i = 0;
        while i < args.len() {
            let valor = args.get(i + 1).copied().ok_or(format!("falta el valor de {}", args[i]))?;
            match args[i] {
                "--pdfium" => op.pdfium = PathBuf::from(valor),
                "--imagenes" => op.imagenes = Some(PathBuf::from(valor)),
                "--vista" => op.vista = Some(PathBuf::from(valor)),
                otro => return Err(format!("opción desconocida: {otro}")),
            }
            i += 2;
        }
        if op.pdfium.as_os_str().is_empty() {
            return Err("falta --pdfium".into());
        }
        Ok(op)
    }
}

/// Comparación visual pieza por pieza (PLAN.md §4, verificación 2).
fn comparar(original: &Path, salida: &Path, cli: &OpcionesComparar) -> Resultado {
    let inicio = Instant::now();
    let datos_o = fs::read(original)?;
    let datos_s = fs::read(salida)?;
    let c = verificar_salida::piezas_para_comparar(
        &lopdf::Document::load_mem(&datos_o)?,
        &lopdf::Document::load_mem(&datos_s)?,
    )?;
    let pdfium = dqz_visual::Pdfium::cargar(&cli.pdfium)?;
    let pag_o = pdfium.abrir(datos_o)?;
    let pag_s = pdfium.abrir(datos_s)?;
    if let Some(ruta) = &cli.vista {
        pag_s.vista(1200)?.guardar(ruta)?;
        println!("vista del pliego: {}", ruta.display());
    }

    let carpeta = cli
        .imagenes
        .clone()
        .unwrap_or_else(|| salida.with_file_name("comparacion"));
    let op = dqz_visual::Opciones::default();
    let res = dqz_visual::comparar(&pag_o, &pag_s, &c, &op, |i, v| {
        fs::create_dir_all(&carpeta).map_err(|e| e.to_string())?;
        let ruta = |que: &str| carpeta.join(format!("pieza{:02}_{}_{que}.png", i, c.piezas[i].pieza));
        v.original.guardar(&ruta("original"))?;
        v.salida.guardar(&ruta("salida"))?;
        v.diferencia().guardar(&ruta("diferencia"))
    })?;

    println!("comparación visual a {} dpi, sin {} mm de borde:", op.dpi, op.borde_mm);
    println!("  nº pieza  píxeles  distintos  con alguna dif.  no blanco (original / salida)");
    for (i, r) in res.iter().enumerate() {
        let pc = |n| 100.0 * r.fraccion(n);
        println!(
            "  {i:>2} {:>5} {:>8}  {:>7.3} %  {:>13.3} %  {:>7.2} % / {:>6.2} %  {}",
            r.pieza,
            r.pixeles,
            pc(r.distintos),
            pc(r.con_diferencia),
            pc(r.contenido_original),
            pc(r.contenido_salida),
            if r.ok {
                "OK"
            } else if r.contenido_original == 0 {
                "FALLA (sin contenido que comparar)"
            } else {
                "FALLA"
            }
        );
    }
    let malas = res.iter().filter(|r| !r.ok).count();
    let peor = res.iter().map(|r| r.fraccion(r.distintos)).fold(0.0, f64::max);
    println!(
        "{} de {} piezas pasan; peor diferencia {:.3} % (umbral {:.1} %)",
        res.len() - malas,
        res.len(),
        100.0 * peor,
        100.0 * op.umbral
    );
    if malas > 0 {
        println!("imágenes de las que fallan: {}", carpeta.display());
    }
    println!("tiempo: {:.2?}", inicio.elapsed());
    Ok(malas == 0)
}

fn informar_verificacion(v: &VerificacionSalida) {
    let si = |b: bool| if b { "OK" } else { "FALLA" };
    let del_original = v.piezas.iter().filter(|p| p.del_original).count();
    let rigidas = v.piezas.iter().filter(|p| p.rigida).count();
    let recortes = v.piezas.iter().filter(|p| p.recorte_contiene).count();
    let n = v.piezas.len();
    println!("verificación estructural: {}", si(v.ok));
    println!(
        "  recursos: {} objetos y {} streams ({:.1} MB) idénticos al original: {} (huella {}…)",
        v.objetos_comparados,
        v.streams_comparados,
        v.bytes_comparados as f64 / 1e6,
        si(v.diferencias_recursos.is_empty()),
        &v.huella_recursos[..16.min(v.huella_recursos.len())]
    );
    println!("  operaciones de cada pieza salidas del original: {del_original}/{n}");
    println!("  matrices rígidas sin espejo: {rigidas}/{n}; recortes que contienen el contorno: {recortes}/{n}");
    println!(
        "  espacios de color nuevos: {}; nombres faltantes: {}; /OCProperties y /OutputIntents: {}; /Group: {}; página: {}",
        v.espacios_de_color_nuevos.len(),
        v.nombres_faltantes.len(),
        si(v.catalogo_ok),
        si(v.grupo_ok),
        si(v.contenido_pagina_ok)
    );
    println!(
        "  reanálisis: {} piezas detectadas, {} coinciden (desvío máx {:.3} mm); largo {:.1} mm (página {:.1}), ancho {:.1} mm (página {:.1})",
        v.piezas_detectadas,
        v.piezas_coinciden,
        v.desvio_max_mm,
        v.largo_detectado,
        v.largo_pagina,
        v.ancho_detectado,
        v.ancho_pagina
    );
    for e in &v.errores {
        println!("  ERROR: {e}");
    }
    for d in v.diferencias_recursos.iter().take(10) {
        println!("  diferencia: {d}");
    }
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
