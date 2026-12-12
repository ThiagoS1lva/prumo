"""Captura a resposta do pedido de controle `get_usage` do `claude` (stream-json).

Sobe o `claude` numa pasta temporária, sem sessão gravada e sem MCPs (`--strict-mcp-config`),
manda só o `get_usage` e encerra. Por padrão pede `skip_behaviors` (sem a varredura das
transcrições); `SEM_BEHAVIORS=0` traz também o `behaviors`, que o Prumo usa na dica de cotas. Nenhuma mensagem é enviada, então nenhum
turno roda e não há gasto de cota. O stdout vai para arquivo (ler o `claude --verbose` por pipe
sem thread trava; veja CLAUDE.md).

Uso: python scripts/get_usage_captura.py [saida.ndjson]
     (padrão: %LOCALAPPDATA%\\prumo\\get-usage-captura\\captura.ndjson)

Antes de virar fixture, troque caminhos, IDs de sessão e e-mail por valores genéricos.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

PRAZO = 60


def main():
    base = os.path.join(os.environ["LOCALAPPDATA"], "prumo", "get-usage-captura")
    os.makedirs(base, exist_ok=True)
    saida = sys.argv[1] if len(sys.argv) > 1 else os.path.join(base, "captura.ndjson")

    claude = shutil.which("claude")
    if not claude:
        sys.exit("claude não encontrado no PATH")

    pasta = tempfile.mkdtemp(prefix="prumo-get-usage-")
    args = [
        claude,
        "-p",
        "--input-format", "stream-json",
        "--output-format", "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--strict-mcp-config",
    ]
    pedido = {
        "type": "control_request",
        "request_id": "captura-1",
        "request": {
            "subtype": "get_usage",
            "skip_behaviors": os.environ.get("SEM_BEHAVIORS") != "0",
        },
    }
    inicio = time.time()
    with open(saida, "w", encoding="utf-8") as out:
        proc = subprocess.Popen(
            args,
            cwd=pasta,
            stdin=subprocess.PIPE,
            stdout=out,
            stderr=subprocess.STDOUT,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        proc.stdin.write((json.dumps(pedido) + "\n").encode("utf-8"))
        proc.stdin.flush()

        resposta = None
        while time.time() - inicio < PRAZO and resposta is None:
            time.sleep(0.5)
            with open(saida, encoding="utf-8", errors="replace") as f:
                for linha in f:
                    if '"control_response"' in linha and "captura-1" in linha:
                        resposta = linha
                        break
        decorrido = time.time() - inicio
        try:
            proc.stdin.close()
            proc.wait(timeout=15)
        except Exception:
            proc.kill()

    shutil.rmtree(pasta, ignore_errors=True)
    if resposta is None:
        sys.exit(f"sem resposta em {PRAZO} s; veja {saida}")
    print(f"resposta em {decorrido:.1f} s; captura em {saida}")
    print(json.dumps(json.loads(resposta), indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
