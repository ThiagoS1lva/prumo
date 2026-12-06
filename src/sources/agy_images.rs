//! Imagens das mensagens do usuário em conversas antigas do Antigravity.
//!
//! O `session/load` do `agy acp` devolve só o texto. As imagens ficam em
//! `~/.gemini/<pasta>/conversations/<id>.db` (SQLite), na coluna `step_payload` dos passos
//! `step_type = 14` (mensagem do usuário), como bytes de PNG/JPEG dentro de um protobuf sem
//! schema público (campos `19 → 9 → 2`). O banco abre **só para leitura**; se o formato mudar,
//! o resultado é "sem imagens" e o histórico segue só com o texto.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

/// Passo de mensagem do usuário na tabela `steps`.
const STEP_USER_INPUT: i64 = 14;
/// Campo do protobuf que agrupa as mídias da mensagem.
const FIELD_MEDIA: u64 = 19;
const MAX_DEPTH: usize = 5;

/// Imagens (bytes originais) de cada mensagem do usuário, na ordem da conversa. `None` se o
/// banco da conversa não existe ou não pôde ser lido.
pub fn user_message_images(db_paths: &[PathBuf], session_id: &str) -> Option<Vec<Vec<Vec<u8>>>> {
    // O id vira nome de arquivo: recusa qualquer coisa que não seja um id simples.
    if session_id.is_empty()
        || !session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    db_paths.iter().find_map(|summaries| {
        let db = summaries
            .parent()?
            .join("conversations")
            .join(format!("{session_id}.db"));
        read_steps(&db)
    })
}

fn read_steps(db: &Path) -> Option<Vec<Vec<Vec<u8>>>> {
    if !db.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let mut stmt = conn
        .prepare("SELECT step_payload FROM steps WHERE step_type = ?1 ORDER BY idx")
        .ok()?;
    let rows = stmt
        .query_map([STEP_USER_INPUT], |r| r.get::<_, Option<Vec<u8>>>(0))
        .ok()?;
    let mut out = Vec::new();
    for row in rows {
        let payload = row.ok()?;
        out.push(payload.map(|p| images_in_payload(&p)).unwrap_or_default());
    }
    Some(out)
}

/// Imagens de um `step_payload`: campos de bytes que começam com a assinatura de PNG ou JPEG,
/// sob o campo 19.
pub fn images_in_payload(payload: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (num, bytes) in length_delimited(payload) {
        if num == FIELD_MEDIA {
            collect(bytes, 1, &mut out);
        }
    }
    out
}

fn collect(bytes: &[u8], depth: usize, out: &mut Vec<Vec<u8>>) {
    if depth > MAX_DEPTH {
        return;
    }
    for (_, inner) in length_delimited(bytes) {
        if is_image(inner) {
            out.push(inner.to_vec());
        } else {
            collect(inner, depth + 1, out);
        }
    }
}

fn is_image(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n") || b.starts_with(b"\xff\xd8\xff")
}

/// Campos de tamanho prefixado (tipo 2) de uma mensagem protobuf. Para no primeiro byte que não
/// faz sentido, já que o trecho pode nem ser uma mensagem (texto, bytes de imagem).
fn length_delimited(buf: &[u8]) -> Vec<(u64, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let Some((key, n)) = varint(buf, i) else {
            break;
        };
        i = n;
        let (num, wire) = (key >> 3, key & 7);
        match wire {
            0 => match varint(buf, i) {
                Some((_, n)) => i = n,
                None => break,
            },
            1 => i += 8,
            5 => i += 4,
            2 => {
                let Some((len, n)) = varint(buf, i) else {
                    break;
                };
                let end = n.saturating_add(len as usize);
                if end > buf.len() {
                    break;
                }
                out.push((num, &buf[n..end]));
                i = end;
            }
            _ => break,
        }
    }
    out
}

fn varint(buf: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *buf.get(i)?;
        i += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some((value, i));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(num: u64, payload: &[u8]) -> Vec<u8> {
        fn push_varint(out: &mut Vec<u8>, mut v: u64) {
            while v >= 0x80 {
                out.push((v & 0x7f) as u8 | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }
        let mut out = Vec::new();
        push_varint(&mut out, (num << 3) | 2);
        push_varint(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nresto-do-arquivo";

    #[test]
    fn acha_imagem_no_caminho_19_9_2() {
        let imagem = field(2, PNG);
        let midia = field(9, &imagem);
        let mut payload = field(1, b"texto da mensagem");
        payload.extend(field(FIELD_MEDIA, &midia));
        assert_eq!(images_in_payload(&payload), vec![PNG.to_vec()]);
    }

    #[test]
    fn ignora_imagem_fora_do_campo_de_midia() {
        // Passos de ferramenta guardam imagens em outro campo: não são da mensagem.
        let payload = field(140, &field(2, PNG));
        assert!(images_in_payload(&payload).is_empty());
    }

    #[test]
    fn varias_imagens_e_lixo_nao_quebram() {
        let jpg = b"\xff\xd8\xff\xe0jpeg".to_vec();
        let mut midia = field(9, &field(2, PNG));
        midia.extend(field(9, &field(2, &jpg)));
        let mut payload = field(FIELD_MEDIA, &midia);
        payload.extend([0xff, 0xff, 0xff]);
        assert_eq!(images_in_payload(&payload), vec![PNG.to_vec(), jpg]);
        assert!(images_in_payload(&[0x9a]).is_empty());
        assert!(images_in_payload(&[]).is_empty());
    }

    #[test]
    fn id_com_caminho_e_recusado() {
        assert!(
            user_message_images(&[PathBuf::from("x/conversation_summaries.db")], "..\\a").is_none()
        );
        assert!(user_message_images(&[], "").is_none());
    }

    #[test]
    fn le_banco_so_com_passos_de_usuario() {
        let dir = std::env::temp_dir().join(format!("prumo_agy_img_{}", std::process::id()));
        let conv = dir.join("conversations");
        std::fs::create_dir_all(&conv).unwrap();
        let db = conv.join("abc-1.db");
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE steps (idx integer, step_type integer, step_payload blob);",
            )
            .unwrap();
            let com_imagem = field(FIELD_MEDIA, &field(9, &field(2, PNG)));
            for (idx, tipo, p) in [
                (0, 14, field(1, b"sem imagem")),
                (1, 132, field(140, &field(2, PNG))),
                (2, 14, com_imagem),
            ] {
                c.execute(
                    "INSERT INTO steps VALUES (?1, ?2, ?3)",
                    rusqlite::params![idx, tipo, p],
                )
                .unwrap();
            }
        }
        let paths = [dir.join("conversation_summaries.db")];
        let got = user_message_images(&paths, "abc-1").unwrap();
        assert_eq!(got, vec![vec![], vec![PNG.to_vec()]]);
        assert!(user_message_images(&paths, "outra").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
