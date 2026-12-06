"""Verifica como `claude mcp`, `agy mcp` e `codex mcp` se comportam (docs/mcp-sync.md, etapa 1).

Cada CLI roda com a configuração numa pasta temporária (`CLAUDE_CONFIG_DIR`, `CODEX_HOME` e, no
`agy`, `USERPROFILE`/`HOME`). No começo e no fim o script compara só a parte de MCPs das
configurações reais, sem mostrar valores. URLs HTTP apontam para um servidor falso em 127.0.0.1.

    python scripts/mcp_cli_teste.py              # verificações
    python scripts/mcp_cli_teste.py --oauth      # inclui o `codex mcp add --url` com OAuth
                                                 # (pode abrir uma aba no navegador)
    python scripts/mcp_cli_teste.py --fixtures   # regrava tests/fixtures/mcp/sync-*

Sai com código 1 se algum comportamento mudou ou se uma configuração real foi alterada.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HOME = Path.home()
FIXTURES = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "mcp"
CODEX = HOME / ".codex" / ".sandbox-bin" / "codex.exe"
TIMEOUT = 60

failures: list[str] = []
hits: list[str] = []


def check(label: str, ok: bool, detail: str = "") -> None:
    print(f"  [{'ok' if ok else 'FALHOU'}] {label}" + (f": {detail}" if detail else ""))
    if not ok:
        failures.append(label)


def note(label: str, value: object) -> None:
    print(f"  [info] {label}: {value}")


class FakeServer(BaseHTTPRequestHandler):
    """Sob `/oauth` anuncia OAuth; no resto responde 404."""

    def _send(self, status: int, body: object = None, headers: dict | None = None) -> None:
        html = isinstance(body, str)
        data = (body if html else json.dumps(body or {})).encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/html; charset=utf-8" if html else "application/json")
        self.send_header("Content-Length", str(len(data)))
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(data)

    def _handle(self) -> None:
        path = self.path.split("?")[0]
        hits.append(f"{self.command} {path}")
        base = f"http://127.0.0.1:{self.server.server_port}"
        if "oauth" not in path:
            self._send(404)
        elif "oauth-protected-resource" in path:
            self._send(200, {"resource": f"{base}/oauth/mcp", "authorization_servers": [f"{base}/oauth"]})
        elif "oauth-authorization-server" in path or "openid-configuration" in path:
            self._send(200, {
                "issuer": f"{base}/oauth",
                "authorization_endpoint": f"{base}/oauth/authorize",
                "token_endpoint": f"{base}/oauth/token",
                "registration_endpoint": f"{base}/oauth/register",
                "response_types_supported": ["code"],
                "code_challenge_methods_supported": ["S256"],
            })
        elif path.endswith("/register"):
            length = int(self.headers.get("Content-Length") or 0)
            asked = json.loads(self.rfile.read(length) or b"{}")
            self._send(201, {**asked, "client_id": "cliente-de-teste"})
        elif path.endswith("/authorize"):
            self._send(200, "<p>Teste do Prumo (scripts/mcp_cli_teste.py). Pode fechar esta aba.</p>")
        else:
            metadata = f"{base}/.well-known/oauth-protected-resource/oauth/mcp"
            self._send(401, headers={"WWW-Authenticate": f'Bearer resource_metadata="{metadata}"'})

    do_GET = do_POST = _handle

    def log_message(self, *_args) -> None:
        pass


def isolated_env(root: Path) -> dict:
    env = dict(os.environ)
    env.update(
        CLAUDE_CONFIG_DIR=str(root / "claude"),
        CODEX_HOME=str(root / "codex"),
        USERPROFILE=str(root / "home"),
        HOME=str(root / "home"),
        NO_PROXY="127.0.0.1",
    )
    return env


def run(env: dict, *args: str, timeout: int = TIMEOUT) -> tuple[int | None, str]:
    """Código `None` quando o processo não terminou no prazo e foi encerrado."""
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    proc = subprocess.Popen(
        args, env=env, cwd=env["USERPROFILE"], stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, creationflags=flags,
    )
    try:
        out, _ = proc.communicate(timeout=timeout)
        code = proc.returncode
    except subprocess.TimeoutExpired:
        proc.kill()
        out, _ = proc.communicate()
        code = None
    text = out.decode("utf-8", errors="replace")
    return code, "\n".join(l for l in text.splitlines() if "PATH aliases" not in l)


def read_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}


def read_toml(path: Path) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8")) if path.exists() else {}


def real_mcp_sections() -> dict:
    """Só os MCPs: o resto desses arquivos muda sozinho com os apps abertos."""
    claude_dir = Path(os.environ.get("CLAUDE_CONFIG_DIR") or HOME)
    claude = read_json(claude_dir / ".claude.json")
    codex_home = Path(os.environ.get("CODEX_HOME") or HOME / ".codex")
    return {
        "claude": [
            claude.get("mcpServers"),
            {k: v.get("mcpServers") for k, v in claude.get("projects", {}).items() if v.get("mcpServers")},
        ],
        "agy": read_json(HOME / ".gemini" / "config" / "mcp_config.json").get("mcpServers"),
        "codex": read_toml(codex_home / "config.toml").get("mcp_servers"),
    }


def test_claude(env: dict, url: str) -> dict:
    print("Claude")
    binary = shutil.which("claude")
    config = Path(env["CLAUDE_CONFIG_DIR"]) / ".claude.json"
    servers = lambda: read_json(config).get("mcpServers", {})
    add = lambda name, entry: run(env, binary, "mcp", "add-json", "-s", "user", name, json.dumps(entry))

    stdio = {"type": "stdio", "command": "cmd", "args": ["/c", "echo", "um"], "env": {"CHAVE": "valor"}}
    code, out = add("teste-stdio", stdio)
    check("add stdio grava na pasta isolada", code == 0 and servers().get("teste-stdio") == stdio, out[:200])

    code, _ = add("teste-stdio", {**stdio, "args": ["/c", "echo", "dois"]})
    check("add com nome existente recusa", code != 0 and servers().get("teste-stdio") == stdio, f"código {code}")

    http = {"type": "http", "url": url, "headers": {"X-Teste": "abc"}}
    code, out = add("teste-http", http)
    check("add http com headers", code == 0 and servers().get("teste-http") == http, out[:200])

    sse = {"type": "sse", "url": url}
    code, out = add("teste-sse", sse)
    check("add sse", code == 0 and servers().get("teste-sse", {}).get("type") == "sse", out[:200])

    snapshot = {"mcpServers": servers()}
    code, _ = run(env, binary, "mcp", "remove", "-s", "user", "teste-sse")
    check("remove", code == 0 and "teste-sse" not in servers())
    code, _ = run(env, binary, "mcp", "remove", "-s", "user", "nao-existe")
    check("remove de nome inexistente falha", code != 0, f"código {code}")
    return snapshot


def test_agy(env: dict, url: str) -> dict:
    print("Antigravity")
    binary = shutil.which("agy")
    config = Path(env["USERPROFILE"]) / ".gemini" / "config" / "mcp_config.json"
    servers = lambda: read_json(config).get("mcpServers", {})
    mcp = lambda *args: run(env, binary, "mcp", *args)

    code, out = mcp("add", "-e", "CHAVE=valor", "teste-stdio", "cmd", "--", "/c", "echo", "um")
    first = servers().get("teste-stdio", {})
    check("add stdio grava na pasta isolada", code == 0 and first.get("env") == {"CHAVE": "valor"}, out[:200])

    mcp("add", "-t", "http", "-H", "X-Teste: abc", "teste-http", url)
    http = servers().get("teste-http", {})
    check("http vira serverUrl + headers", http.get("serverUrl") == url and http.get("headers") == {"X-Teste": "abc"})

    data = read_json(config)
    data["mcpServers"]["teste-http"]["campoExtra"] = 1
    config.write_text(json.dumps(data), encoding="utf-8")

    code, _ = mcp("add", "teste-stdio", "cmd", "--", "/c", "echo", "dois")
    again = servers().get("teste-stdio", {})
    check("add com nome existente sobrescreve", code == 0 and again.get("args", [])[-1:] == ["dois"])
    check("a sobrescrita descarta o env antigo", not again.get("env"))
    check("add preserva campos extras de outros servidores", servers().get("teste-http", {}).get("campoExtra") == 1)

    mcp("disable", "teste-stdio")
    check("disable grava disabled: true", servers().get("teste-stdio", {}).get("disabled") is True)
    snapshot = {"mcpServers": servers()}

    code, _ = mcp("add", "teste-stdio", "cmd", "--", "/c", "echo", "tres")
    after = servers().get("teste-stdio", {})
    check("add sobre desativado reativa", code == 0 and not after.get("disabled"), f"disabled={after.get('disabled')}")

    code, _ = mcp("add", "-t", "sse", "teste-sse", url)
    check("add sse é recusado", "teste-sse" not in servers(), f"código {code}")
    code, _ = mcp("remove", "teste-stdio")
    check("remove", code == 0 and "teste-stdio" not in servers())
    code, _ = mcp("remove", "nao-existe")
    note("código do remove de nome inexistente", code)
    return snapshot


CODEX_SEED = """# comentário de outra chave
model = "modelo-de-teste"

# comentário do bloco de MCPs
[mcp_servers.intocado]
command = "cmd"
args = ["/c", "echo"]
env_vars = ["VARIAVEL"]
startup_timeout_sec = 30

[mcp_servers.desligado]
command = "cmd"
args = ["/c", "echo"]
enabled = false
tool_timeout_sec = 15

[mcp_servers.com-header]
url = "https://example.com/mcp"
http_headers = { X-Teste = "abc" }
bearer_token_env_var = "TOKEN_DE_TESTE"
"""


def test_codex(env: dict, url: str) -> tuple[str, list]:
    print("Codex")
    config = Path(env["CODEX_HOME"]) / "config.toml"
    config.write_text(CODEX_SEED, encoding="utf-8")
    servers = lambda: read_toml(config).get("mcp_servers", {})
    mcp = lambda *args: run(env, str(CODEX), "mcp", *args)
    untouched = servers()["intocado"]

    code, out = mcp("add", "teste-stdio", "--env", "CHAVE=valor", "--", "cmd", "/c", "echo", "um")
    check("add stdio grava na pasta isolada", code == 0 and servers().get("teste-stdio", {}).get("env") == {"CHAVE": "valor"}, out[:200])
    check("add preserva campos de outros servidores", servers().get("intocado") == untouched)
    text = config.read_text(encoding="utf-8")
    check("add preserva comentários fora de mcp_servers", "# comentário de outra chave" in text)
    check("add apaga comentários do bloco mcp_servers", "# comentário do bloco de MCPs" not in text)

    hits.clear()
    code, out = mcp("add", "teste-http", "--url", url)
    check("add --url contata o servidor (procura OAuth)", bool(hits))
    check("add --url sem OAuth termina sozinho", code == 0 and servers().get("teste-http") == {"url": url}, out[:200])

    snapshot = config.read_text(encoding="utf-8")
    code, out = mcp("list", "--json")
    listed = json.loads(out[out.index("[") :]) if "[" in out else []
    by_name = {s["name"]: s for s in listed}
    check("list --json lista todos", code == 0 and set(by_name) == set(servers()))
    check("list --json marca o desativado", by_name.get("desligado", {}).get("enabled") is False)

    code, _ = mcp("add", "teste-stdio", "--", "cmd", "/c", "echo", "dois")
    again = servers().get("teste-stdio", {})
    check("add com nome existente sobrescreve", code == 0 and again.get("args", [])[-1:] == ["dois"])
    check("a sobrescrita descarta o env antigo", not again.get("env"))

    code, _ = mcp("add", "desligado", "--", "cmd", "/c", "echo")
    after = servers().get("desligado", {})
    check("add sobre desativado reativa", code == 0 and after.get("enabled", True) is True)
    note("tool_timeout_sec depois da sobrescrita", after.get("tool_timeout_sec"))

    code, _ = mcp("remove", "teste-stdio")
    check("remove", code == 0 and "teste-stdio" not in servers())
    code, out = mcp("remove", "nao-existe")
    note("remove de nome inexistente", f"código {code}, {out.strip()[:100]}")
    return snapshot, listed


def test_codex_oauth(env: dict, url: str) -> None:
    print("Codex: add --url em servidor com OAuth")
    config = Path(env["CODEX_HOME"]) / "config.toml"
    hits.clear()
    code, out = run(env, str(CODEX), "mcp", "add", "teste-oauth", "--url", url, timeout=20)
    note("código (None = bloqueou até ser encerrado)", code)
    note("gravou no config", "teste-oauth" in read_toml(config).get("mcp_servers", {}))
    note("abriu o navegador", any(h.endswith("/authorize") for h in hits))
    note("pedidos ao servidor", sorted(set(hits)))
    note("saída", " | ".join(l.strip() for l in out.splitlines() if l.strip())[:300])


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    missing = [n for n in ("claude", "agy") if not shutil.which(n)]
    if not CODEX.exists():
        missing.append("codex")
    if missing:
        print(f"CLI não encontrado: {', '.join(missing)}")
        return 1

    server = ThreadingHTTPServer(("127.0.0.1", 0), FakeServer)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    before = real_mcp_sections()

    with tempfile.TemporaryDirectory(prefix="prumo-mcp-", ignore_cleanup_errors=True) as tmp:
        root = Path(tmp)
        for sub in ("claude", "codex", "home"):
            (root / sub).mkdir()
        env = isolated_env(root)
        for exe, label in ((shutil.which("claude"), "claude"), (shutil.which("agy"), "agy"), (str(CODEX), "codex")):
            note(f"versão do {label}", run(env, exe, "--version")[1].strip())

        claude = test_claude(env, f"{base}/mcp")
        agy = test_agy(env, f"{base}/mcp")
        check("add http no claude e no agy não contata o servidor", not hits, str(sorted(set(hits))))
        codex_toml, codex_list = test_codex(env, f"{base}/mcp")
        if "--oauth" in sys.argv:
            test_codex_oauth(env, f"{base}/oauth/mcp")

    server.shutdown()
    print("Configurações reais")
    after = real_mcp_sections()
    for name in before:
        check(f"MCPs reais do {name} intactos", before[name] == after[name])

    if "--fixtures" in sys.argv and not failures:
        # Porta fixa para a fixture não mudar a cada execução.
        fix = lambda text: text.replace(base, "http://127.0.0.1:8000")
        dump = lambda value: fix(json.dumps(value, indent=2, ensure_ascii=False)) + "\n"
        for name, text in (
            ("sync-claude.json", dump(claude)),
            ("sync-agy-config.json", dump(agy)),
            ("sync-codex-config.toml", fix(codex_toml)),
            ("sync-codex-list.json", dump(codex_list)),
        ):
            (FIXTURES / name).write_text(text, encoding="utf-8", newline="\n")
        print(f"Fixtures regravadas em {FIXTURES}")

    print(f"\n{len(failures)} falha(s)" if failures else "\nTudo como esperado.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
