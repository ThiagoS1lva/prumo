//! JSONC (JSON com comentários e vírgulas finais) com a posição de cada valor, para editar
//! arquivos de configuração trocando só o trecho que muda. Comentários, ordem das chaves e
//! formatação do resto do arquivo ficam como estavam.

use anyhow::{Result, bail};
use serde_json::{Map, Value};

/// Um valor e o trecho `start..end` (em bytes) que ele ocupa no texto.
#[derive(Debug, Clone)]
pub struct Node {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Scalar,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub key: String,
    pub key_start: usize,
    pub value: Node,
}

impl Node {
    pub fn members(&self) -> &[Member] {
        match &self.kind {
            Kind::Object(members) => members,
            _ => &[],
        }
    }

    /// Com chave repetida vale a última, como no `JSON.parse`.
    pub fn get(&self, key: &str) -> Option<&Member> {
        self.members().iter().rev().find(|m| m.key == key)
    }

    pub fn is_object(&self) -> bool {
        matches!(self.kind, Kind::Object(_))
    }

    /// Converte o trecho em `serde_json::Value`.
    pub fn to_value(&self, text: &str) -> Result<Value> {
        Ok(match &self.kind {
            Kind::Object(members) => {
                let mut map = Map::new();
                for m in members {
                    map.insert(m.key.clone(), m.value.to_value(text)?);
                }
                Value::Object(map)
            }
            Kind::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|n| n.to_value(text))
                    .collect::<Result<_>>()?,
            ),
            Kind::Scalar => serde_json::from_str(&text[self.start..self.end])?,
        })
    }
}

/// Lê o texto inteiro. Aceita BOM, `//`, `/* */` e vírgula antes de `}` ou `]`.
pub fn parse(text: &str) -> Result<Node> {
    let mut p = Parser {
        s: text.as_bytes(),
        i: if text.starts_with('\u{feff}') { 3 } else { 0 },
    };
    let root = p.value()?;
    p.skip()?;
    if p.i != p.s.len() {
        bail!("conteúdo depois do fim do JSON (byte {})", p.i);
    }
    Ok(root)
}

/// `parse` seguido de `to_value`.
pub fn to_value(text: &str) -> Result<Value> {
    parse(text)?.to_value(text)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn skip(&mut self) -> Result<()> {
        self.i = skip_trivia(self.s, self.i)?;
        Ok(())
    }

    fn value(&mut self) -> Result<Node> {
        self.skip()?;
        let start = self.i;
        let kind = match self.peek() {
            Some(b'{') => self.object()?,
            Some(b'[') => self.array()?,
            Some(b'"') => {
                self.string()?;
                Kind::Scalar
            }
            Some(_) => {
                while self
                    .peek()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
                {
                    self.i += 1;
                }
                if self.i == start {
                    bail!("valor inválido no byte {start}");
                }
                Kind::Scalar
            }
            None => bail!("fim inesperado do arquivo"),
        };
        Ok(Node {
            start,
            end: self.i,
            kind,
        })
    }

    fn string(&mut self) -> Result<String> {
        let start = self.i;
        self.i += 1;
        loop {
            match self.peek() {
                Some(b'\\') => self.i += 2,
                Some(b'"') => {
                    self.i += 1;
                    break;
                }
                Some(b'\n') | None => bail!("texto sem aspas de fechamento no byte {start}"),
                Some(_) => self.i += 1,
            }
        }
        let raw = std::str::from_utf8(&self.s[start..self.i])?;
        Ok(serde_json::from_str(raw)?)
    }

    fn object(&mut self) -> Result<Kind> {
        self.i += 1;
        let mut members = Vec::new();
        loop {
            self.skip()?;
            match self.peek() {
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Kind::Object(members));
                }
                Some(b'"') => {}
                _ => bail!("esperava uma chave no byte {}", self.i),
            }
            let key_start = self.i;
            let key = self.string()?;
            self.skip()?;
            if self.peek() != Some(b':') {
                bail!("esperava `:` no byte {}", self.i);
            }
            self.i += 1;
            let value = self.value()?;
            members.push(Member {
                key,
                key_start,
                value,
            });
            self.skip()?;
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {}
                _ => bail!("esperava `,` ou `}}` no byte {}", self.i),
            }
        }
    }

    fn array(&mut self) -> Result<Kind> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.skip()?;
            if self.peek() == Some(b']') {
                self.i += 1;
                return Ok(Kind::Array(items));
            }
            items.push(self.value()?);
            self.skip()?;
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {}
                _ => bail!("esperava `,` ou `]` no byte {}", self.i),
            }
        }
    }
}

/// Pula espaços e comentários a partir de `i`.
fn skip_trivia(s: &[u8], mut i: usize) -> Result<usize> {
    loop {
        while s.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if s[i.min(s.len())..].starts_with(b"//") {
            while s.get(i).is_some_and(|&b| b != b'\n') {
                i += 1;
            }
        } else if s[i.min(s.len())..].starts_with(b"/*") {
            let Some(end) = s[i + 2..].windows(2).position(|w| w == b"*/") else {
                bail!("comentário sem fechamento no byte {i}");
            };
            i += end + 4;
        } else {
            return Ok(i);
        }
    }
}

/// Quebra de linha usada pelo arquivo.
pub fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |i| i + 1)
}

/// Recuo da linha onde está `pos`, se `pos` for o primeiro conteúdo dela.
fn own_line_indent(text: &str, pos: usize) -> Option<&str> {
    let start = line_start(text, pos);
    let prefix = &text[start..pos];
    prefix
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
        .then_some(prefix)
}

/// `json` formatado com o recuo de quem o recebe; a primeira linha não leva recuo.
pub fn pretty(value: &Value, indent: &str, newline: &str) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.lines()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line.to_string()
            } else {
                format!("{indent}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join(newline)
}

/// Aplica trocas `(início, fim, novo texto)` que não se sobrepõem.
fn splice(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut out = text.to_string();
    for (start, end, new) in edits {
        out.replace_range(start..end, &new);
    }
    out
}

/// Troca o valor de um nó por `new` (já formatado).
pub fn replace(text: &str, node: &Node, new: &str) -> String {
    splice(text, vec![(node.start, node.end, new.to_string())])
}

/// Troca o valor de `member` por `value`, formatado com o recuo da chave.
pub fn replace_value(text: &str, member: &Member, value: &Value) -> String {
    let indent = own_line_indent(text, member.key_start).unwrap_or("");
    replace(text, &member.value, &pretty(value, indent, newline(text)))
}

/// Remove o membro `index` do objeto, com a vírgula que o separa e o comentário da mesma
/// linha. Os comentários das outras linhas ficam.
pub fn remove_member(text: &str, object: &Node, index: usize) -> Result<String> {
    let members = object.members();
    let Some(member) = members.get(index) else {
        bail!("membro inexistente");
    };
    let s = text.as_bytes();
    let own_line = own_line_indent(text, member.key_start).is_some();
    let mut start = if own_line {
        line_start(text, member.key_start)
    } else {
        member.key_start
    };
    let mut end = member.value.end;
    let mut edits = Vec::new();
    let after = skip_trivia(s, end)?;
    if s.get(after) == Some(&b',') {
        end = after + 1;
    } else if index > 0 {
        // Último membro: sai a vírgula que vem depois do anterior.
        let comma = skip_trivia(s, members[index - 1].value.end)?;
        if s.get(comma) == Some(&b',') && comma < member.key_start {
            edits.push((comma, comma + 1, String::new()));
        }
    }
    // O resto da linha, se for só espaço ou um comentário `//`.
    let mut j = end;
    while matches!(s.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    if s[j.min(s.len())..].starts_with(b"//") {
        while s.get(j).is_some_and(|&b| b != b'\n' && b != b'\r') {
            j += 1;
        }
    }
    match s.get(j) {
        Some(b'\r') if s.get(j + 1) == Some(&b'\n') && own_line => end = j + 2,
        Some(b'\n') if own_line => end = j + 1,
        Some(b'\r' | b'\n') | None => end = j,
        _ if !own_line => {}
        // Outro conteúdo na mesma linha: mantém a quebra e o recuo de quem vem depois.
        _ => start = member.key_start,
    }
    edits.push((start, end, String::new()));
    Ok(splice(text, edits))
}

/// Põe `"key": value` como primeiro membro do objeto.
pub fn insert_first(text: &str, object: &Node, key: &str, value: &Value) -> String {
    let key_json = Value::String(key.to_string()).to_string();
    match object.members().first() {
        Some(first) => match own_line_indent(text, first.key_start) {
            Some(indent) => {
                let at = line_start(text, first.key_start);
                let body = pretty(value, indent, newline(text));
                let line = format!("{indent}{key_json}: {body},{}", newline(text));
                splice(text, vec![(at, at, line)])
            }
            None => {
                let line = format!("{key_json}: {}, ", serde_json::to_string(value).unwrap());
                splice(text, vec![(first.key_start, first.key_start, line)])
            }
        },
        None => {
            let body = serde_json::to_string(value).unwrap_or_default();
            replace(text, object, &format!("{{ {key_json}: {body} }}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE: &str = "\u{feff}{\n  // topo\n  \"a\": 1, /* meio */\n  \"b\": [true, null, \"x\\\"y\",], // fim de b\n  \"c\": { \"d\": -2.5e3 },\n}\n";

    #[test]
    fn jsonc_le_comentarios_virgulas_finais_e_bom() {
        let v = to_value(SAMPLE).unwrap();
        assert_eq!(
            v,
            json!({ "a": 1, "b": [true, null, "x\"y"], "c": { "d": -2500.0 } })
        );
        let root = parse(SAMPLE).unwrap();
        let b = root.get("b").unwrap();
        assert!(SAMPLE[b.value.start..b.value.end].starts_with("[true"));
    }

    #[test]
    fn jsonc_rejeita_texto_quebrado() {
        for bad in [
            "{",
            "{\"a\" 1}",
            "{\"a\": 1} x",
            "{/* sem fim",
            "{\"a\": }",
            "[1 2]",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn jsonc_remove_membro_e_preserva_comentarios() {
        let root = parse(SAMPLE).unwrap();
        let out = remove_member(SAMPLE, &root, 1).unwrap();
        assert!(out.contains("// topo") && out.contains("/* meio */"));
        assert!(!out.contains("fim de b"));
        assert_eq!(
            to_value(&out).unwrap(),
            json!({ "a": 1, "c": { "d": -2500.0 } })
        );

        // Último membro sem vírgula final: some a vírgula do anterior.
        let text = "{\r\n  \"a\": 1, // a\r\n  \"b\": 2\r\n}\r\n";
        let out = remove_member(text, &parse(text).unwrap(), 1).unwrap();
        assert_eq!(out, "{\r\n  \"a\": 1 // a\r\n}\r\n");

        let text = "{\"a\": 1, \"b\": 2}";
        let out = remove_member(text, &parse(text).unwrap(), 0).unwrap();
        assert_eq!(to_value(&out).unwrap(), json!({ "b": 2 }));
        let out = remove_member(text, &parse(text).unwrap(), 1).unwrap();
        assert_eq!(to_value(&out).unwrap(), json!({ "a": 1 }));
    }

    #[test]
    fn jsonc_insere_e_troca_valor_no_recuo_do_arquivo() {
        let text = "{\n    // c\n    \"a\": 1\n}\n";
        let root = parse(text).unwrap();
        let out = insert_first(text, &root, "z", &json!(true));
        assert_eq!(out, "{\n    // c\n    \"z\": true,\n    \"a\": 1\n}\n");

        let root = parse(&out).unwrap();
        let out = replace_value(&out, root.get("a").unwrap(), &json!({ "k": [1] }));
        assert!(out.contains("    \"a\": {\n      \"k\": [\n        1\n      ]\n    }\n}"));
        assert!(out.contains("// c"));

        let empty = "{}";
        let out = insert_first(empty, &parse(empty).unwrap(), "x", &json!(1));
        assert_eq!(to_value(&out).unwrap(), json!({ "x": 1 }));
    }
}
