"""Mede quantos `node.exe` um MCP por `npx` abre em comparação com `node <entrypoint>` direto.

Cria numa pasta temporária um pacote falso (`pkg-exemplo`, um MCP stdio em Node), instala-o num
projeto (para o `npx` achar sem rede) e copia-o para uma "pasta global" falsa. Roda `claude -p`
com o haiku (uma chamada por rodada, gasta um pouco de cota) com `--strict-mcp-config`, para só
o MCP de teste subir, e conta os `node.exe` descendentes do `claude` durante a execução.
Só olha o NOME dos processos; não lê linha de comando.

Uso: python scripts/mcp_node_direto_medida.py [rodadas]     (padrão: 2 rodadas por cenário)

Não toca na configuração real do `claude` nem no npm global.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

import psutil

PACOTE = "pkg-exemplo"

# O shebang é obrigatório: sem ele o shim `.cmd` do npm abre o .js no Windows Script Host.
SERVIDOR_JS = r"""#!/usr/bin/env node
const rl = require('readline').createInterface({ input: process.stdin });
rl.on('line', (linha) => {
  let msg;
  try { msg = JSON.parse(linha); } catch { return; }
  if (msg.id === undefined) return;
  let result = {};
  if (msg.method === 'initialize') {
    result = {
      protocolVersion: (msg.params && msg.params.protocolVersion) || '2024-11-05',
      capabilities: { tools: {} },
      serverInfo: { name: 'pkg-exemplo', version: '1.0.0' },
    };
  } else if (msg.method === 'tools/list') {
    result = { tools: [] };
  }
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result }) + '\n');
});
"""


def preparar(base):
    """Devolve (pasta do projeto, caminho do entrypoint na 'pasta global')."""
    fonte = os.path.join(base, "fonte", PACOTE)
    os.makedirs(fonte)
    with open(os.path.join(fonte, "package.json"), "w", encoding="utf-8") as f:
        json.dump({"name": PACOTE, "version": "1.0.0", "bin": {PACOTE: "server.js"}}, f)
    with open(os.path.join(fonte, "server.js"), "w", encoding="utf-8") as f:
        f.write(SERVIDOR_JS)
    projeto = os.path.join(base, "projeto")
    os.makedirs(projeto)
    with open(os.path.join(projeto, "package.json"), "w", encoding="utf-8") as f:
        json.dump({"name": "projeto-exemplo", "version": "1.0.0"}, f)
    inst = subprocess.run(
        ["npm.cmd", "install", "--no-audit", "--no-fund", "--install-links", fonte],
        cwd=projeto, capture_output=True, text=True, timeout=120)
    if inst.returncode != 0:
        sys.exit("npm install falhou:\n" + inst.stdout[-500:] + inst.stderr[-500:])
    glob = os.path.join(base, "global", "node_modules", PACOTE)
    shutil.copytree(fonte, glob)
    return projeto, os.path.join(glob, "server.js")


def contar(raiz):
    """Nomes dos descendentes vivos de `raiz`."""
    try:
        return [p.name().lower() for p in psutil.Process(raiz).children(recursive=True)]
    except psutil.Error:
        return []


def rodar(claude, projeto, servidor):
    cfg = os.path.join(projeto, "mcp-teste.json")
    with open(cfg, "w", encoding="utf-8") as f:
        json.dump({"mcpServers": {"exp": servidor}}, f)
    cmd = [claude, "-p", "Responda apenas: ok", "--model", "haiku", "--no-session-persistence",
           "--output-format", "stream-json", "--verbose",
           "--strict-mcp-config", "--mcp-config", cfg]
    # A saída vai para arquivo: com `--verbose` ela enche o pipe e o claude bloquearia escrevendo
    # enquanto este script só amostra processos.
    arquivo = os.path.join(projeto, "saida.ndjson")
    melhor = []
    with open(arquivo, "w", encoding="utf-8") as out:
        proc = subprocess.Popen(cmd, cwd=projeto, stdin=subprocess.DEVNULL, stdout=out,
                                stderr=subprocess.DEVNULL)
        limite = time.time() + 90
        while proc.poll() is None:
            if time.time() > limite:
                proc.kill()
                break
            atual = contar(proc.pid)
            if atual.count("node.exe") >= melhor.count("node.exe"):
                melhor = atual
            time.sleep(0.1)
        proc.wait()
    with open(arquivo, encoding="utf-8", errors="replace") as f:
        saida = f.read()
    status = None
    for linha in saida.splitlines():
        try:
            ev = json.loads(linha)
        except ValueError:
            continue
        if ev.get("type") == "system" and ev.get("subtype") == "init":
            alvo = [s for s in ev.get("mcp_servers", []) if s.get("name") == "exp"]
            status = alvo[0].get("status") if alvo else "ausente"
    return melhor.count("node.exe"), sorted(set(melhor)), status, proc.returncode


def main():
    rodadas = int(sys.argv[1]) if len(sys.argv) > 1 else 2
    claude = shutil.which("claude")
    if not claude:
        sys.exit("claude não encontrado no PATH")
    base = tempfile.mkdtemp(prefix="prumo-medida-")
    try:
        projeto, entrypoint = preparar(base)
        cenarios = {
            "npx": {"command": "npx.cmd", "args": ["-y", PACOTE]},
            "node direto": {"command": "node", "args": [entrypoint]},
        }
        resultado = {nome: [] for nome in cenarios}
        for i in range(rodadas):
            for nome, servidor in cenarios.items():
                n, procs, status, codigo = rodar(claude, projeto, servidor)
                resultado[nome].append(n)
                print(f"rodada {i + 1} | {nome:11} | node.exe={n} | status={status} "
                      f"| saída={codigo} | processos={procs}")
        for nome, valores in resultado.items():
            print(f"{nome:11}: node.exe por rodada = {valores}")
    finally:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
