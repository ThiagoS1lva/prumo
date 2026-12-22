//! Leitura do arquivo aberto no leitor lateral, fora da thread da UI: limite de tamanho,
//! codificação e, nos arquivos de código, as linhas e as cores (`code`).

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use super::code::{self, Colors, Rows};

/// Acima disto o leitor mostra só o começo do arquivo e avisa.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// Tempo colorindo antes de entregar o texto: arquivo comum já aparece com as cores prontas (sem
/// piscar a cada recarga), e um dump grande aparece logo e ganha as cores aos poucos.
const FIRST_COLORS: Duration = Duration::from_millis(60);
const BATCH: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Io(String),
    Binary,
}

pub struct Loaded {
    pub text: Arc<str>,
    pub rows: Rows,
    pub colors: Colors,
    pub truncated: bool,
}

pub enum Msg {
    Loaded {
        modified: Option<SystemTime>,
        result: Result<Loaded, LoadError>,
    },
    /// Continuação das cores de um arquivo grande.
    Colors(Colors),
}

/// Lê `path` numa thread. Soltar o `Receiver` (outro arquivo aberto) encerra a leitura.
pub fn spawn(path: &Path, as_code: bool) -> Receiver<Msg> {
    let (tx, rx) = channel();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        // A data vem antes da leitura: mudança no meio dela provoca outra recarga.
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let (text, truncated) = match read(&path) {
            Ok(read) => read,
            Err(error) => {
                // Sem data no erro de leitura (arquivo em uso): o leitor tenta de novo.
                let modified = modified.filter(|_| error == LoadError::Binary);
                let _ = tx.send(Msg::Loaded {
                    modified,
                    result: Err(error),
                });
                return;
            }
        };
        if !as_code {
            let _ = tx.send(Msg::Loaded {
                modified,
                result: Ok(Loaded {
                    text: text.into(),
                    rows: Rows::default(),
                    colors: Colors::default(),
                    truncated,
                }),
            });
            return;
        }
        let (rows, end) = code::split_rows(&text);
        let truncated = truncated || end < text.len();
        let text: Arc<str> = text[..end].into();
        let mut painter = code::Highlighter::new(&path, &text);
        let colors = painter
            .as_mut()
            .map(|p| p.advance(Instant::now() + FIRST_COLORS))
            .unwrap_or_default();
        let first = Msg::Loaded {
            modified,
            result: Ok(Loaded {
                text: text.clone(),
                rows,
                colors,
                truncated,
            }),
        };
        if tx.send(first).is_err() {
            return;
        }
        while let Some(p) = painter.as_mut().filter(|p| !p.done()) {
            let batch = p.advance(Instant::now() + BATCH);
            if tx.send(Msg::Colors(batch)).is_err() {
                return;
            }
        }
    });
    rx
}

fn read(path: &Path) -> Result<(String, bool), LoadError> {
    let io = |e: std::io::Error| LoadError::Io(e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(io)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    let truncated = bytes.len() > MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    let mut text = decode(&bytes).ok_or(LoadError::Binary)?;
    if truncated && let Some(end) = text.rfind('\n') {
        // Não mostra uma linha pela metade como se fosse inteira.
        text.truncate(end + 1);
    }
    Ok((text, truncated))
}

/// Texto em UTF-8, UTF-16 (o SQL Server salva scripts assim) ou, na falta, Windows-1252.
/// `None` quando o conteúdo é binário.
fn decode(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(decode_8bit(rest));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Some(decode_utf16(rest, u16::from_le_bytes));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Some(decode_utf16(rest, u16::from_be_bytes));
    }
    if !bytes.contains(&0) {
        return Some(decode_8bit(bytes));
    }
    // UTF-16 sem BOM: em texto ocidental, quase todo byte alto é zero e nenhum byte baixo é.
    let sample = &bytes[..bytes.len().min(4096)];
    let zeros = |start: usize| {
        sample
            .iter()
            .skip(start)
            .step_by(2)
            .filter(|b| **b == 0)
            .count()
    };
    let (even, odd, pairs) = (zeros(0), zeros(1), sample.len() / 2);
    if even == 0 && odd * 10 > pairs * 7 {
        Some(decode_utf16(bytes, u16::from_le_bytes))
    } else if odd == 0 && even * 10 > pairs * 7 {
        Some(decode_utf16(bytes, u16::from_be_bytes))
    } else {
        None
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| unit(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn decode_8bit(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        // O corte em `MAX_BYTES` pode ter caído no meio de um caractere.
        Err(e) if e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => bytes.iter().map(|b| windows_1252(*b)).collect(),
    }
}

fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: &str = "SELECT 'ação';\n";

    #[test]
    fn decodifica_utf8_utf16_e_windows_1252() {
        let le: Vec<u8> = SQL.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = SQL.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let with = |bom: &[u8], body: &[u8]| [bom, body].concat();
        for bytes in [
            SQL.as_bytes().to_vec(),
            with(&[0xEF, 0xBB, 0xBF], SQL.as_bytes()),
            with(&[0xFF, 0xFE], &le),
            with(&[0xFE, 0xFF], &be),
            le,
            be,
            b"SELECT 'a\xe7\xe3o';\n".to_vec(),
        ] {
            assert_eq!(decode(&bytes).as_deref(), Some(SQL), "{bytes:?}");
        }
        assert_eq!(decode(b"").as_deref(), Some(""));
    }

    #[test]
    fn binario_nao_vira_texto() {
        assert_eq!(
            decode(&[0x89, b'P', b'N', b'G', 0, 0, 0, 13, 1, 2, 0, 0]),
            None
        );
    }

    #[test]
    fn arquivo_grande_e_cortado_numa_linha_inteira() {
        let dir = std::env::temp_dir().join(format!("prumo-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dump.sql");
        let line = "INSERT INTO t VALUES ('ação');\n";
        std::fs::write(&file, line.repeat(MAX_BYTES / line.len() + 100)).unwrap();
        let (text, truncated) = read(&file).unwrap();
        assert!(truncated);
        assert!(text.len() <= MAX_BYTES && text.len() > MAX_BYTES - 100);
        assert!(text.ends_with(line));
        std::fs::write(&file, line).unwrap();
        assert_eq!(read(&file), Ok((line.to_string(), false)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
