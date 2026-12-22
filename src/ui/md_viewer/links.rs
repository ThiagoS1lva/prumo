//! Arquivos citados na conversa: quais abrem no leitor lateral, e a conversão das menções em links.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;

use super::conversation_artifacts;

/// Extensões que abrem no leitor. HTML fica de fora: o link continua abrindo no navegador.
const EXTENSIONS: &[&str] = &[
    "md", "markdown", "sql", "rs", "py", "js", "jsx", "mjs", "cjs", "ts", "tsx", "json", "jsonc",
    "jsonl", "ndjson", "toml", "yaml", "yml", "css", "scss", "xml", "vue", "svelte", "java", "kt",
    "dart", "go", "c", "h", "cc", "cpp", "hpp", "cs", "php", "rb", "lua", "swift", "sh", "bash",
    "ps1", "psm1", "bat", "cmd", "txt", "log", "csv", "tsv", "ini", "cfg", "conf", "diff", "patch",
    "graphql", "prisma", "proto", "tf",
];

/// Arquivo citado e a linha, quando o link traz uma (`arquivo.sql:42`, `arquivo.sql#L42`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLink {
    pub path: PathBuf,
    pub line: Option<u32>,
}

impl FileLink {
    fn url(&self) -> String {
        let url = path_to_file_url(&self.path);
        match self.line {
            Some(line) => format!("{url}#L{line}"),
            None => url,
        }
    }
}

/// Resolve uma URL ou caminho clicado no chat para um arquivo de texto existente no disco.
pub fn resolve_file_link(
    url: &str,
    cwd: Option<&Path>,
    conversation_id: Option<&str>,
) -> Option<FileLink> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return None;
    }

    let (location, fragment) = match trimmed.find(['#', '?']) {
        Some(at) => (&trimmed[..at], &trimmed[at..]),
        None => (trimmed, ""),
    };
    let (location, suffix_line) = split_line_suffix(location);
    let line = suffix_line.or_else(|| leading_number(fragment.strip_prefix("#L")?));

    let file_url = location
        .strip_prefix("file:///")
        .or_else(|| location.strip_prefix("file://"));
    let decoded = percent_decode(file_url.unwrap_or(location));
    let candidate = PathBuf::from(normalize_windows_path(&decoded));
    if !is_text_path(&candidate) || is_secret(&candidate) || is_network(&decoded) {
        return None;
    }
    let found = |path: PathBuf| Some(FileLink { path, line });
    if (file_url.is_some() || candidate.is_absolute()) && candidate.is_file() {
        return found(candidate);
    }
    if file_url.is_some() {
        return None;
    }

    // Relativo ao projeto (`cwd`).
    if let Some(dir) = cwd {
        let joined = dir.join(&candidate);
        if joined.is_file() {
            return found(joined);
        }
    }
    // As pastas dos agentes só guardam `.md`; procurar nelas por todo nome de código citado
    // listaria a pasta à toa.
    if !is_markdown_path(&candidate) {
        return None;
    }

    // Relativo à pasta de artefatos (`brain/<conversation_id>`).
    if let Some(cid) = conversation_id {
        for art in conversation_artifacts(cid) {
            if art.file_name() == candidate.file_name() {
                return found(art);
            }
        }
    }

    // Relativo a `~/.claude/plans/`.
    if let Some(cdir) = crate::sources::claude_sessions::claude_dir() {
        let plan = cdir.join("plans").join(&candidate);
        if plan.is_file() {
            return found(plan);
        }
    }

    None
}

/// `resolve_file_link` com memória curta: a resposta em andamento refaz os links a cada quadro, e
/// cada menção custaria uma consulta ao disco.
fn resolve_cached(
    raw: &str,
    cwd: Option<&Path>,
    conversation_id: Option<&str>,
) -> Option<FileLink> {
    type Key = (String, Option<PathBuf>, Option<String>);
    type Cache = HashMap<Key, (Instant, Option<FileLink>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    const TTL: Duration = Duration::from_secs(2);
    let key = (
        raw.to_string(),
        cwd.map(Path::to_path_buf),
        conversation_id.map(str::to_string),
    );
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((at, link)) = cache.get(&key)
        && at.elapsed() < TTL
    {
        return link.clone();
    }
    let link = resolve_file_link(raw, cwd, conversation_id);
    if cache.len() >= 1000 {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), link.clone()));
    link
}

/// Separa `:42`, `:42:5` ou `:42-50` do fim do caminho.
fn split_line_suffix(location: &str) -> (&str, Option<u32>) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r":(\d+)(?:[:-]\d+)?$").expect("regex da linha"));
    match re.captures(location) {
        Some(caps) => (
            &location[..caps.get(0).unwrap().start()],
            caps[1].parse().ok(),
        ),
        None => (location, None),
    }
}

fn leading_number(s: &str) -> Option<u32> {
    let end = s.bytes().take_while(u8::is_ascii_digit).count();
    s[..end].parse().ok()
}

/// Transforma menções soltas ou em crases de arquivos de texto existentes (ex.:
/// `` `docs/PLANO.md` `` ou `src/main.rs:42`) em links clicáveis `[texto](file:///...)`, preservando links já existentes e
/// blocos de código cercados.
pub fn linkify_file_mentions(
    md: &str,
    cwd: Option<&Path>,
    conversation_id: Option<&str>,
) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        // Casa:
        // 1. Links Markdown existentes `[...](...)` -> preservados como estão.
        // 2. Código inline com o caminho: `` `caminho/arquivo.sql:42` ``.
        // 3. Caminho solto com uma das extensões, com ou sem a linha.
        let ext = EXTENSIONS.join("|");
        let line = r"(?::\d+(?:[:-]\d+)?)?";
        Regex::new(&format!(
            r"(?i)(\[[^\]]+\]\([^)]+\))|`([^`\r\n]+?\.(?:{ext}){line})`|(?:^|[\s(\[;,])([A-Za-z0-9_./\\:\-]+\.(?:{ext})\b{line})"
        ))
        .expect("regex de menções de arquivos")
    });
    if !re.is_match(md) {
        return md.to_string();
    }

    let mut out = String::with_capacity(md.len());
    let mut fence: Option<char> = None;

    for chunk in md.split_inclusive('\n') {
        let trimmed = chunk.trim_start();
        if let Some(ch) = fence {
            if trimmed.starts_with(ch)
                && trimmed.bytes().take_while(|&b| b == ch as u8).count() >= 3
            {
                fence = None;
            }
            out.push_str(chunk);
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some('`');
            out.push_str(chunk);
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some('~');
            out.push_str(chunk);
            continue;
        }

        let replaced = re.replace_all(chunk, |caps: &regex::Captures| {
            // Link Markdown já pronto: não mexe.
            if let Some(existing) = caps.get(1) {
                return existing.as_str().to_string();
            }
            // Caminho em crases `` `foo.md` ``.
            if let Some(code_path) = caps.get(2) {
                let raw = code_path.as_str();
                if let Some(resolved) = resolve_cached(raw, cwd, conversation_id) {
                    return format!("[`{raw}`]({})", resolved.url());
                }
                return caps[0].to_string();
            }
            // Caminho solto `docs/PLANO.md`.
            if let Some(bare) = caps.get(3) {
                let full = caps.get(0).unwrap();
                let prefix = &chunk[full.start()..bare.start()];
                let raw = bare.as_str();
                if let Some(resolved) = resolve_cached(raw, cwd, conversation_id) {
                    // Em crases como as outras: a menção vira um chip mono na cor do link.
                    return format!("{prefix}[`{raw}`]({})", resolved.url());
                }
                return caps[0].to_string();
            }
            caps[0].to_string()
        });
        out.push_str(&replaced);
    }
    out
}

fn path_to_file_url(path: &Path) -> String {
    let mut encoded = String::new();
    for c in path.to_string_lossy().chars() {
        match c {
            '\\' => encoded.push('/'),
            // Quebrariam a URL ou o link do Markdown.
            ' ' | '%' | '#' | '?' | '(' | ')' => encoded.push_str(&format!("%{:02X}", c as u32)),
            _ => encoded.push(c),
        }
    }
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn is_markdown_path(path: &Path) -> bool {
    has_extension(path, &["md", "markdown"])
}

fn is_text_path(path: &Path) -> bool {
    has_extension(path, EXTENSIONS)
}

/// Arquivos de dados com credenciais (login dos CLIs, `.env`): o Prumo não os lê nem a pedido de
/// um link. Código e documentação com esses nomes (`tokens.rs`, `secrets.md`) continuam abrindo.
fn is_secret(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    if name.starts_with(".env") {
        return true;
    }
    let data = [
        "json", "jsonc", "toml", "yaml", "yml", "txt", "ini", "cfg", "conf", "xml", "csv",
    ];
    if !has_extension(path, &data) {
        return false;
    }
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    ["credential", "secret", "oauth", "password"]
        .iter()
        .any(|word| name.contains(word))
        || ["auth", "token", ".claude"].contains(&stem)
        || stem.ends_with("_token")
        || stem.ends_with("-token")
}

/// `\\servidor\pasta`: só consultar se existe já conecta ao servidor citado, com o login do Windows.
fn is_network(path: &str) -> bool {
    path.starts_with("\\\\") || path.starts_with("//")
}

fn normalize_windows_path(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        s[1..].replace('/', "\\")
    } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s.replace('/', "\\")
    } else {
        s.to_string()
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("prumo-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn resolve(url: &str, dir: Option<&Path>) -> Option<(PathBuf, Option<u32>)> {
        resolve_file_link(url, dir, None).map(|l| (l.path, l.line))
    }

    #[test]
    fn resolve_url_file_com_ancora_e_caminho_relativo() {
        let dir = temp("md-test");
        let docs = dir.join("docs C#");
        std::fs::create_dir_all(&docs).unwrap();
        let file = docs.join("meu plano (100%).md");
        std::fs::write(&file, "# Olá\n").unwrap();

        let url = format!("{}#L10-L20", path_to_file_url(&file));
        assert_eq!(resolve(&url, None), Some((file.clone(), Some(10))));
        std::fs::write(dir.join("a b.md"), "").unwrap();
        assert_eq!(
            resolve("a b.md", Some(&dir)),
            Some((dir.join("a b.md"), None))
        );
        // Links externos não são interceptados.
        assert_eq!(resolve("https://example.com/README.md", Some(&dir)), None);
        assert_eq!(resolve("HTTPS://example.com/a.sql", Some(&dir)), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_sql_e_codigo_com_a_linha() {
        let dir = temp("link-linha");
        let file = dir.join("001_init.sql");
        std::fs::write(&file, "SELECT 1;\n").unwrap();
        for (url, line) in [
            ("001_init.sql", None),
            ("001_init.sql:42", Some(42)),
            ("001_init.sql:42:5", Some(42)),
            ("001_init.sql:42-50", Some(42)),
            ("001_init.sql#L42-L50", Some(42)),
            ("001_init.sql#nota", None),
        ] {
            assert_eq!(
                resolve(url, Some(&dir)),
                Some((file.clone(), line)),
                "{url}"
            );
        }
        let absolute = format!("{}:7", file.display());
        assert_eq!(resolve(&absolute, None), Some((file.clone(), Some(7))));
        assert_eq!(resolve("nao_existe.sql", Some(&dir)), None);
        std::fs::write(dir.join("app.exe"), "").unwrap();
        assert_eq!(resolve("app.exe", Some(&dir)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn credenciais_nao_viram_link() {
        let dir = temp("link-segredo");
        let blocked = [
            ".credentials.json",
            "acp_token.json",
            "auth.json",
            ".env.json",
            "client_secret.json",
            ".claude.json",
            "token.txt",
        ];
        let allowed = ["tokens.rs", "auth.ts", "secrets.md", "package.json"];
        for name in blocked.iter().chain(&allowed) {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        for name in blocked {
            assert_eq!(resolve(name, Some(&dir)), None, "{name}");
        }
        for name in allowed {
            assert!(resolve(name, Some(&dir)).is_some(), "{name}");
        }
        assert!(is_network(r"\\servidor\pasta\a.sql") && !is_network("C:/a.sql"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linkifica_mencoes_sem_quebrar_links_nem_codigo_cercado() {
        let dir = temp("linkify");
        for name in ["README.md", "a.sql", "b.json"] {
            std::fs::write(dir.join(name), "x\n").unwrap();
        }
        let input = "Veja `README.md` e também README.md.\nLink pronto: [README.md](file:///x/README.md).\n```\nREADME.md a.sql\n```\nRode `a.sql:12`, a.sql:3 e b.json; `nada.sql` não existe.";
        let out = linkify_file_mentions(input, Some(&dir), None);
        assert!(out.contains("[`README.md`](file:///"));
        assert!(out.contains("e também [`README.md`](file:///"));
        assert!(out.contains("[README.md](file:///x/README.md)"));
        assert!(out.contains("```\nREADME.md a.sql\n```"));
        assert!(out.contains("[`a.sql:12`](file:///") && out.contains("a.sql#L12)"));
        assert!(out.contains("[`a.sql:3`](file:///") && out.contains("a.sql#L3)"));
        assert!(out.contains("[`b.json`](file:///"));
        assert!(out.contains("`nada.sql` não existe"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
