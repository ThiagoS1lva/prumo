"""Experimento: o que o `claude` faz quando o `--mcp-config` repete o nome de um MCP que já
existe em outra fonte, sem `--strict-mcp-config`?

Monta numa pasta temporária um projeto com `.mcp.json` (servidor `exp-dup` = marcador A) e um
`--mcp-config` com o mesmo nome (marcador B). Cada servidor falso grava uma linha no seu log ao
subir. Depois de UMA chamada do haiku (gasta um pouco de cota), conta quantas vezes cada um subiu
e mostra o `mcp_servers` do evento `init`.

Uso: python scripts/mcp_nome_duplicado.py          (roda o experimento)
     python scripts/mcp_nome_duplicado.py --controle   (sem --mcp-config: o A precisa subir 1x,
                                                       senão o .mcp.json nem era carregado)
     python scripts/mcp_nome_duplicado.py --escopo user|local   (o servidor A vem de
                                                       `claude mcp add` num CLAUDE_CONFIG_DIR
                                                       temporário, sem login nem cota)
     python scripts/mcp_nome_duplicado.py --servidor <log>   (modo servidor, usado pelo claude)

Não lê credenciais; usa o login normal do `claude`. Os MCPs do usuário (em ~/.claude.json) também
sobem nessa chamada, como em qualquer `claude -p`.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

NOME = "exp-dup"


def servidor(log):
    """MCP mínimo por stdio: registra que subiu e responde ao handshake."""
    with open(log, "a", encoding="utf-8") as f:
        f.write(f"subiu pid={os.getpid()}\n")
    for linha in sys.stdin:
        try:
            msg = json.loads(linha)
        except ValueError:
            continue
        if "id" not in msg:
            continue
        metodo = msg.get("method")
        if metodo == "initialize":
            resultado = {
                "protocolVersion": msg.get("params", {}).get("protocolVersion", "2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": NOME, "version": "0"},
            }
        elif metodo == "tools/list":
            resultado = {"tools": []}
        else:
            resultado = {}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": resultado}) + "\n")
        sys.stdout.flush()


def entrada(log):
    return {
        "command": sys.executable,
        "args": [os.path.abspath(__file__), "--servidor", log],
    }


def linhas(log):
    if not os.path.exists(log):
        return 0
    with open(log, encoding="utf-8") as f:
        return len(f.readlines())


def rodar(controle=False, escopo="project"):
    claude = shutil.which("claude")
    if not claude:
        sys.exit("claude não encontrado no PATH")
    pasta = tempfile.mkdtemp(prefix="prumo-exp-dup-")
    log_a = os.path.join(pasta, "A.log")
    log_b = os.path.join(pasta, "B.log")
    env = None
    if escopo == "project":
        with open(os.path.join(pasta, ".mcp.json"), "w", encoding="utf-8") as f:
            json.dump({"mcpServers": {NOME: entrada(log_a)}}, f)
        os.makedirs(os.path.join(pasta, ".claude"))
        with open(os.path.join(pasta, ".claude", "settings.local.json"), "w", encoding="utf-8") as f:
            json.dump({"enableAllProjectMcpServers": True}, f)
    else:
        # user/local: config do claude numa pasta temporária (sem login, sem tocar na real).
        # A chamada ao modelo falha por falta de login; o que importa é o `init` e o marcador.
        env = dict(os.environ, CLAUDE_CONFIG_DIR=os.path.join(pasta, "cfg"))
        e = entrada(log_a)
        add = subprocess.run(
            [claude, "mcp", "add", "--scope", escopo, NOME, "--", e["command"], *e["args"]],
            cwd=pasta, env=env, capture_output=True, text=True, timeout=60,
            encoding="utf-8", errors="replace")
        print("mcp add:", add.returncode, (add.stdout + add.stderr).strip()[:200])
    cfg = os.path.join(pasta, "extra.json")
    with open(cfg, "w", encoding="utf-8") as f:
        json.dump({"mcpServers": {NOME: entrada(log_b)}}, f)

    cmd = [
        claude, "-p", "Responda apenas: ok", "--model", "haiku",
        "--no-session-persistence", "--output-format", "stream-json", "--verbose",
    ]
    if not controle:
        cmd += ["--mcp-config", cfg]
    ini = time.time()
    proc = subprocess.run(cmd, cwd=pasta, env=env, capture_output=True, text=True, timeout=180,
                          encoding="utf-8", errors="replace")
    print(f"claude saiu com {proc.returncode} em {time.time() - ini:.1f}s")
    for linha in proc.stdout.splitlines():
        try:
            ev = json.loads(linha)
        except ValueError:
            continue
        if ev.get("type") == "system" and ev.get("subtype") == "init":
            alvo = [s for s in ev.get("mcp_servers", []) if s.get("name") == NOME]
            print("init mcp_servers com o nome do teste:", alvo)
            print("total de servidores no init:", len(ev.get("mcp_servers", [])))
    time.sleep(1)
    print(f"A (.mcp.json) subiu {linhas(log_a)}x | B (--mcp-config) subiu {linhas(log_b)}x")
    if proc.returncode != 0:
        print(proc.stderr[-800:])
    shutil.rmtree(pasta, ignore_errors=True)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--servidor":
        servidor(sys.argv[2])
    else:
        escopo = "project"
        if "--escopo" in sys.argv:
            escopo = sys.argv[sys.argv.index("--escopo") + 1]
        rodar(controle="--controle" in sys.argv, escopo=escopo)
