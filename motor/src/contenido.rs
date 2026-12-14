//! Corte de un content stream en operaciones con su posición en bytes.
//!
//! La salida copia cada operación del original tal cual (los mismos bytes),
//! sin pasar los números por `lopdf`, que guarda los reales como `f32`. Las
//! operaciones salen en el mismo orden y con el mismo operador que las de
//! [`crate::pdf_in::operaciones`]; [`cortar_y_comparar`] lo comprueba.

use lopdf::content::Operation;

/// Una operación: operandos más operador, en `datos[inicio..fin]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub operador: String,
    pub inicio: usize,
    pub fin: usize,
}

fn blanco(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn delimitador(c: u8) -> bool {
    b"()<>[]{}/%".contains(&c)
}

/// Corta el contenido en operaciones. Los comentarios y los espacios entre
/// operaciones quedan afuera. Los operandos sueltos al final se ignoran,
/// como hace `lopdf`.
pub fn cortar(datos: &[u8]) -> Result<Vec<Op>, String> {
    let n = datos.len();
    let mut ops = Vec::new();
    let mut i = 0;
    let mut inicio_op: Option<usize> = None;
    // Profundidad de arreglos y diccionarios.
    let mut anidado: i32 = 0;
    while i < n {
        let c = datos[i];
        if blanco(c) {
            i += 1;
            continue;
        }
        if c == b'%' {
            while i < n && datos[i] != b'\n' && datos[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        let inicio = i;
        inicio_op.get_or_insert(inicio);
        match c {
            b'(' => {
                let mut prof = 0;
                loop {
                    if i >= n {
                        return Err(format!("cadena sin cerrar en el byte {inicio}"));
                    }
                    match datos[i] {
                        b'\\' => i += 1,
                        b'(' => prof += 1,
                        b')' => {
                            prof -= 1;
                            if prof == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if datos.get(i + 1) == Some(&b'<') => {
                anidado += 1;
                i += 2;
            }
            b'<' => match datos[i..].iter().position(|&b| b == b'>') {
                Some(k) => i += k + 1,
                None => return Err(format!("cadena hexadecimal sin cerrar en el byte {inicio}")),
            },
            b'>' if datos.get(i + 1) == Some(&b'>') => {
                anidado -= 1;
                i += 2;
            }
            b'[' | b'{' => {
                anidado += 1;
                i += 1;
            }
            b']' | b'}' => {
                anidado -= 1;
                i += 1;
            }
            b'/' => {
                i += 1;
                while i < n && !blanco(datos[i]) && !delimitador(datos[i]) {
                    i += 1;
                }
            }
            b')' | b'>' => return Err(format!("delimitador inesperado en el byte {inicio}")),
            _ => {
                while i < n && !blanco(datos[i]) && !delimitador(datos[i]) {
                    i += 1;
                }
                let palabra = &datos[inicio..i];
                let operando = anidado > 0
                    || matches!(palabra[0], b'0'..=b'9' | b'+' | b'-' | b'.')
                    || matches!(palabra, b"true" | b"false" | b"null");
                if operando {
                    continue;
                }
                let operador = String::from_utf8_lossy(palabra).into_owned();
                let desde = inicio_op.take().unwrap_or(inicio);
                if operador == "BI" {
                    let fin = imagen_en_linea(datos, i)
                        .ok_or_else(|| format!("imagen en línea sin EI en el byte {inicio}"))?;
                    ops.push(Op { operador, inicio: desde, fin });
                    i = fin;
                } else {
                    ops.push(Op { operador, inicio: desde, fin: i });
                }
                anidado = 0;
            }
        }
    }
    Ok(ops)
}

/// Desde después de `BI`: salta el diccionario hasta `ID`, un blanco, los
/// datos y devuelve la posición después de `EI`.
fn imagen_en_linea(datos: &[u8], mut i: usize) -> Option<usize> {
    let n = datos.len();
    // Busca la palabra ID.
    loop {
        while i < n && blanco(datos[i]) {
            i += 1;
        }
        if i + 1 >= n {
            return None;
        }
        if &datos[i..i + 2] == b"ID" && datos.get(i + 2).is_none_or(|&c| blanco(c)) {
            i += 3;
            break;
        }
        // Salta un token cualquiera.
        let c = datos[i];
        if c == b'(' || c == b'<' {
            let cierre = if c == b'(' { b')' } else { b'>' };
            i += datos[i..].iter().position(|&b| b == cierre)? + 1;
        } else {
            i += 1;
            while i < n && !blanco(datos[i]) && !delimitador(datos[i]) {
                i += 1;
            }
        }
    }
    // EI precedido por un blanco y seguido de un blanco, un delimitador o el final.
    let mut k = i;
    while k + 1 < n {
        if &datos[k..k + 2] == b"EI"
            && k > 0
            && blanco(datos[k - 1])
            && datos.get(k + 2).is_none_or(|&c| blanco(c) || delimitador(c))
        {
            return Some(k + 2);
        }
        k += 1;
    }
    None
}

/// Corta el contenido y comprueba que coincida operación por operación con lo
/// que lee `lopdf` (y por lo tanto el intérprete).
pub fn cortar_y_comparar(datos: &[u8], lopdf: &[Operation]) -> Result<Vec<Op>, String> {
    let ops = cortar(datos)?;
    if ops.len() != lopdf.len() {
        return Err(format!(
            "el corte del contenido no coincide con lopdf: {} contra {} operaciones",
            ops.len(),
            lopdf.len()
        ));
    }
    if let Some(i) = ops.iter().zip(lopdf).position(|(a, b)| a.operador != b.operator) {
        return Err(format!(
            "el corte del contenido no coincide con lopdf en la operación {i}: {} contra {}",
            ops[i].operador, lopdf[i].operator
        ));
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corta_con_cadenas_arreglos_y_comentarios() {
        let d = b"q 1 0 0 1 0 0 cm % comentario ) (\n[(a\\)b) -2 (c)] TJ /P <</MCID 3>> BDC\n(x (y) z) Tj <41 42> Tj EMC Q";
        let ops = cortar(d).unwrap();
        let nombres: Vec<&str> = ops.iter().map(|o| o.operador.as_str()).collect();
        assert_eq!(nombres, ["q", "cm", "TJ", "BDC", "Tj", "Tj", "EMC", "Q"]);
        assert_eq!(&d[ops[1].inicio..ops[1].fin], b"1 0 0 1 0 0 cm");
        assert_eq!(&d[ops[2].inicio..ops[2].fin], b"[(a\\)b) -2 (c)] TJ");
        assert_eq!(&d[ops[3].inicio..ops[3].fin], b"/P <</MCID 3>> BDC");
        let (lopdf, ok) = crate::pdf_in::operaciones(d);
        assert!(ok);
        cortar_y_comparar(d, &lopdf).unwrap();
    }

    #[test]
    fn imagen_en_linea_es_una_operacion() {
        let d = b"q BI /W 2 /H 1 /BPC 8 /CS /G ID \x00\xff EI Q";
        let ops = cortar(d).unwrap();
        let nombres: Vec<&str> = ops.iter().map(|o| o.operador.as_str()).collect();
        assert_eq!(nombres, ["q", "BI", "Q"]);
        assert!(d[ops[1].inicio..ops[1].fin].ends_with(b"EI"));
    }
}
