"""Captura do protocolo ACP do `agy` (fase 1 da v0.3, docs/v0.3.md).

Rode num PowerShell comum (fora de harness de agente):

    python scripts/acp_captura.py

Abre uma conversa nova numa pasta descartável (%LOCALAPPDATA%\\prumo\\acp-teste),
pede para escolher o modelo (use o mais barato) e roda as etapas, cada uma num
processo `agy acp` novo que retoma a conversa por `session/load`:

    allow   aprovação permitida (cria ola.txt)
    deny    aprovação negada (tchau.txt)
    cancel  interrupção (session/cancel no primeiro trecho da resposta)
    modes   set_mode, set_config_option (mode, thought_level), set_model
    plan    turno no modo plan
    skip    processo com --dangerously-skip-permissions

São 6 turnos curtos de modelo. As linhas brutas (ida e volta) vão para
%LOCALAPPDATA%\\prumo\\acp-captura\\<etapa>.ndjson, fora do repositório: têm
caminhos e IDs reais e só entram em tests/fixtures/ depois de anonimizadas.

Para repetir uma etapa só: python scripts/acp_captura.py <etapa> <modelo>

Aprovações: com o "toolPermission": "always-proceed" no settings.json do agy, o
modo `default` nunca pede aprovação. Para capturar `session/request_permission`,
troque temporariamente para "request-review" e rode
`python scripts/acp_captura.py aprovacao` (comando permitido, comando negado,
edição de arquivo), na mesma conversa da rodada anterior.

Imagens (docs/imagens.md, fase 0): `python scripts/acp_captura.py imagem` manda um
PNG pequeno com a pergunta da cor (1 turno) e grava também o `session/load` seguinte,
para ver como o histórico devolve a imagem.

MCP (docs/mcp.md, fase 0): `python scripts/acp_captura.py mcp` passa um servidor MCP
stdio local de teste no `session/new` (`mcpServers`) e roda 1 turno curto para verificar
o schema aceito pelo `agy acp`, se soma aos globais e como chegam os `tool_call` de MCP.

Nada passa por shell (o Git Bash transformaria "/..." em caminho).
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

BASE = Path(os.environ["LOCALAPPDATA"]) / "prumo"
WORK = BASE / "acp-teste"
OUT = BASE / "acp-captura"
STATE = OUT / "state.json"
STAGES = ["allow", "deny", "cancel", "modes", "plan", "skip"]
# Precisam de "toolPermission": "request-review" no settings.json do agy.
APPROVAL_STAGES = ["ask-cmd-allow", "ask-cmd-deny", "ask-edit"]


class Client:
    def __init__(self, stage, extra_args=()):
        OUT.mkdir(parents=True, exist_ok=True)
        WORK.mkdir(parents=True, exist_ok=True)
        self.log = open(OUT / f"{stage}.ndjson", "w", encoding="utf-8")
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            ["agy", "acp", *extra_args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(WORK),
        )
        self.q = queue.Queue()
        self.next_id = 0
        self.policy = None  # função(params) -> resultado do session/request_permission
        threading.Thread(target=self._read, daemon=True).start()
        threading.Thread(target=self._err, daemon=True).start()

    def _write_log(self, direction, msg):
        rec = {"t": int((time.monotonic() - self.t0) * 1000), "dir": direction, "msg": msg}
        self.log.write(json.dumps(rec, ensure_ascii=False) + "\n")
        self.log.flush()

    def _read(self):
        for raw in self.proc.stdout:
            line = raw.decode("utf-8", "replace").rstrip("\r\n")
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                self._write_log("in-raw", line)
                continue
            self._write_log("in", msg)
            self.q.put(msg)
        self.q.put(None)

    def _err(self):
        for raw in self.proc.stderr:
            self._write_log("err", raw.decode("utf-8", "replace").rstrip("\r\n"))

    def send(self, msg):
        self._write_log("out", msg)
        self.proc.stdin.write((json.dumps(msg, ensure_ascii=False) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        return self.next_id

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def handle_agent_request(self, msg):
        method = msg.get("method")
        if method == "session/request_permission" and self.policy:
            result = self.policy(msg["params"])
            print(f"  aprovação pedida -> {result['outcome']}")
            self.send({"jsonrpc": "2.0", "id": msg["id"], "result": result})
        else:
            self.send({
                "jsonrpc": "2.0",
                "id": msg["id"],
                "error": {"code": -32601, "message": f"não suportado: {method}"},
            })

    def wait(self, req_id, timeout=240, on_update=None):
        """Espera a resposta de `req_id`, tratando pedidos e notificações no caminho."""
        deadline = time.monotonic() + timeout
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError(f"sem resposta para o pedido {req_id}")
            try:
                msg = self.q.get(timeout=left)
            except queue.Empty:
                continue
            if msg is None:
                raise RuntimeError("o agy encerrou")
            if "method" in msg and "id" in msg:
                self.handle_agent_request(msg)
            elif "method" in msg:
                if on_update:
                    on_update(msg)
            elif msg.get("id") == req_id:
                if "error" in msg:
                    print(f"  erro em {req_id}: {msg['error']}")
                return msg

    def call(self, method, params, **kw):
        return self.wait(self.request(method, params), **kw)

    def drain(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                msg = self.q.get(timeout=max(0.05, end - time.monotonic()))
            except queue.Empty:
                break
            if msg is None:
                break
            if "method" in msg and "id" in msg:
                self.handle_agent_request(msg)

    def close(self):
        try:
            self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            subprocess.run(["taskkill", "/PID", str(self.proc.pid), "/T", "/F"], capture_output=True)
        time.sleep(0.3)
        self.log.close()


def initialize(c):
    return c.call("initialize", {
        "protocolVersion": 1,
        "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
        "clientInfo": {"name": "prumo", "version": "0.3.0-captura"},
    }, timeout=60)


def pick(kind):
    """Escolhe a opção do tipo `kind` (`allow_once`, `reject_once`...).

    Sem ela, cai na primeira opção que comece com `allow`/`reject`.
    """
    prefix = kind.split("_")[0]

    def policy(params):
        opts = params.get("options", [])
        print(f"  opções: {[(o.get('optionId'), o.get('kind'), o.get('name')) for o in opts]}")
        chosen = next((o for o in opts if o.get("kind") == kind), None)
        chosen = chosen or next((o for o in opts if str(o.get("kind", "")).startswith(prefix)), None)
        if chosen:
            return {"outcome": {"outcome": "selected", "optionId": chosen["optionId"]}}
        return {"outcome": {"outcome": "cancelled"}}
    return policy


def prompt(c, sid, text, images=(), **kw):
    blocks = [{"type": "image", "mimeType": "image/png", "data": data} for data in images]
    blocks.append({"type": "text", "text": text})
    return c.call("session/prompt", {"sessionId": sid, "prompt": blocks}, **kw)


def red_png_base64(side=32):
    """PNG vermelho sólido, gerado aqui para não depender de arquivo."""
    import base64
    import struct
    import zlib

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    raw = b"".join(b"\x00" + b"\xff\x00\x00" * side for _ in range(side))
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )
    return base64.b64encode(png).decode()


def run_dummy_mcp_server():
    """Servidor MCP stdio mínimo (sem dependências externas) para testar `mcpServers` no ACP."""
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            continue
        method = req.get("method")
        req_id = req.get("id")
        if req_id is None:
            continue
        if method == "initialize":
            result = {
                "protocolVersion": req.get("params", {}).get("protocolVersion", "2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "prumo-teste", "version": "0.1.0"},
            }
        elif method == "tools/list":
            result = {
                "tools": [
                    {
                        "name": "ping",
                        "description": "Responde pong para validar a conexão MCP.",
                        "inputSchema": {"type": "object", "properties": {}},
                    }
                ]
            }
        elif method == "tools/call":
            result = {"content": [{"type": "text", "text": "pong"}]}
        else:
            result = {}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
        sys.stdout.flush()


def stage_mcp(model):
    """Captura `session/new` passando `mcpServers` não-vazio + 1 turno chamando a tool `ping`."""
    print("\n== mcp")
    server = {
        "name": "prumo-teste",
        "command": sys.executable,
        "args": [str(Path(__file__).resolve()), "mcp-server"],
        "env": [],
    }
    c = Client("mcp", ["--dangerously-skip-permissions"])
    try:
        initialize(c)
        resp = c.call("session/new", {"cwd": str(WORK), "mcpServers": [server]}, timeout=120)
        if "result" not in resp:
            print(f"  session/new falhou: {resp.get('error')}")
            return
        sid = resp["result"]["sessionId"]
        c.drain(1.5)
        c.call(
            "session/set_config_option",
            {"sessionId": sid, "configId": "model", "value": model},
            timeout=30,
        )
        r = prompt(
            c,
            sid,
            "Liste os nomes dos servidores MCP disponíveis para você e chame a ferramenta ping "
            "do servidor prumo-teste, se ela existir. Responda em uma linha.",
        )
        print(f"  fim: {json.dumps(r.get('result', r.get('error')), ensure_ascii=False)}")
        c.drain(2.0)
    finally:
        c.close()


def stage_image(sid, model):
    """Turno com imagem e, num processo novo, o `session/load` que devolve o histórico."""
    run_stage("imagem", sid, model)
    print("\n== imagem-load")
    c = Client("imagem-load")
    try:
        initialize(c)
        c.call("session/load", {"sessionId": sid, "cwd": str(WORK), "mcpServers": []}, timeout=120)
        c.drain(2.0)
    finally:
        c.close()


def stage_new():
    """Cria a conversa e devolve (sessionId, modelo escolhido)."""
    c = Client("new")
    try:
        initialize(c)
        resp = c.call("session/new", {"cwd": str(WORK), "mcpServers": []}, timeout=120)
        if "result" not in resp:
            raise SystemExit(f"session/new falhou: {resp.get('error')}")
        c.drain(1.5)
    finally:
        c.close()
    result = resp["result"]
    sid = result["sessionId"]
    models = result.get("models", {}).get("availableModels", [])
    print(f"\nConversa {sid}. Modelos ({len(models)}):")
    for i, m in enumerate(models, 1):
        desc = m.get("description") or ""
        print(f"  {i:2}. {m.get('modelId')}  {m.get('name', '')}  {desc}")
    print(f"Atual: {result.get('models', {}).get('currentModelId')}")
    choice = input("\nNúmero (ou id) do modelo mais barato: ").strip()
    model = models[int(choice) - 1]["modelId"] if choice.isdigit() else choice
    STATE.write_text(json.dumps({"sessionId": sid, "model": model}), encoding="utf-8")
    return sid, model


def run_stage(stage, sid, model):
    print(f"\n== {stage}")
    extra = ["--dangerously-skip-permissions"] if stage == "skip" else []
    c = Client(stage, extra)
    try:
        initialize(c)
        c.call("session/load", {"sessionId": sid, "cwd": str(WORK), "mcpServers": []}, timeout=120)
        c.drain(1.0)
        c.call("session/set_config_option", {"sessionId": sid, "configId": "model", "value": model}, timeout=30)
        if stage == "allow":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("allow_once")
            r = prompt(c, sid, "Crie um arquivo chamado ola.txt contendo apenas a palavra oi. Não faça mais nada.")
        elif stage == "deny":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("reject_once")
            r = prompt(c, sid, "Crie um arquivo chamado tchau.txt contendo apenas a palavra tchau. Se for negado, apenas pare.")
        elif stage == "cancel":
            sent = {"done": False}

            def on_update(msg):
                upd = msg.get("params", {}).get("update", {})
                if not sent["done"] and upd.get("sessionUpdate") == "agent_message_chunk":
                    sent["done"] = True
                    c.notify("session/cancel", {"sessionId": sid})

            r = prompt(c, sid, "Escreva os números de 1 a 300, um por linha, sem nenhum comentário.", on_update=on_update)
        elif stage == "modes":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "plan"}, timeout=30)
            c.call("session/set_config_option", {"sessionId": sid, "configId": "mode", "value": "accept-edits"}, timeout=30)
            c.call("session/set_config_option", {"sessionId": sid, "configId": "thought_level", "value": "low"}, timeout=30)
            c.call("session/set_model", {"sessionId": sid, "modelId": model}, timeout=30)
            c.policy = pick("allow_once")
            r = prompt(c, sid, "Troque o conteúdo de ola.txt para: oi de novo. Não faça mais nada.")
        elif stage == "plan":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "plan"}, timeout=30)
            c.policy = pick("reject_once")
            r = prompt(c, sid, "Planeje em no máximo 3 passos curtos como adicionar um README.md a esta pasta. Não execute nada.")
        elif stage == "skip":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("reject_once")
            r = prompt(c, sid, "Crie um arquivo chamado skip.txt contendo apenas ok. Não faça mais nada.")
        elif stage == "ask-cmd-allow":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("allow_once")
            r = prompt(c, sid, "Rode no terminal o comando: echo oi. Não faça mais nada.")
        elif stage == "ask-cmd-deny":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("reject_once")
            r = prompt(c, sid, "Rode no terminal o comando: echo tchau. Se for negado, apenas pare, sem tentar de novo.")
        elif stage == "imagem":
            r = prompt(c, sid, "Qual a cor desta imagem? Responda com uma palavra.", images=[red_png_base64()])
        elif stage == "ask-edit":
            c.call("session/set_mode", {"sessionId": sid, "modeId": "default"}, timeout=30)
            c.policy = pick("allow_once")
            r = prompt(c, sid, "Crie um arquivo chamado pedido.txt contendo apenas a palavra pedido. Não faça mais nada.")
        else:
            raise SystemExit(f"etapa desconhecida: {stage}")
        print(f"  fim: {json.dumps(r.get('result', r.get('error')), ensure_ascii=False)}")
        c.drain(2.0)
    finally:
        c.close()


def main():
    args = sys.argv[1:]
    if args == ["mcp-server"]:
        run_dummy_mcp_server()
        return
    if os.environ.get("SSH_CONNECTION") or os.environ.get("ANTIGRAVITY_AGENT"):
        raise SystemExit(
            "Rode num terminal comum: este ambiente (SSH ou harness de agente) faz o agy "
            "usar outro armazenamento de login e responder 'Authentication required'."
        )
    if args == ["mcp"] or (len(args) == 2 and args[0] == "mcp"):
        if len(args) == 2:
            model = args[1]
        elif STATE.exists():
            model = json.loads(STATE.read_text(encoding="utf-8")).get("model", "gemini-4-hydrogen-low")
        else:
            model = "gemini-4-hydrogen-low"
        stage_mcp(model)
        print(f"\nPronto. Captura em {OUT / 'mcp.ndjson'}")
        return
    if args == ["aprovacao"]:
        settings = Path(os.environ["USERPROFILE"]) / ".gemini" / "antigravity-cli" / "settings.json"
        policy = json.loads(settings.read_text(encoding="utf-8")).get("toolPermission")
        if policy != "request-review":
            raise SystemExit(
                f'toolPermission em {settings} está "{policy}". Troque temporariamente por '
                '"request-review" (guarde o valor atual) e rode de novo; o agy só pede aprovação assim.'
            )
        st = json.loads(STATE.read_text(encoding="utf-8"))
        for stage in APPROVAL_STAGES:
            try:
                run_stage(stage, st["sessionId"], st["model"])
            except Exception as e:
                print(f"  falhou: {e}")
        print(f'\nPronto. Volte o toolPermission para "always-proceed". Capturas em {OUT}')
        return
    if args == ["imagem"]:
        if STATE.exists():
            st = json.loads(STATE.read_text(encoding="utf-8"))
            sid, model = st["sessionId"], st["model"]
        else:
            sid, model = stage_new()
        stage_image(sid, model)
        print(f"\nPronto. Capturas em {OUT} (imagem.ndjson e imagem-load.ndjson)")
        return
    if args:
        st = json.loads(STATE.read_text(encoding="utf-8"))
        model = args[1] if len(args) > 1 else st["model"]
        run_stage(args[0], st["sessionId"], model)
        return
    sid, model = stage_new()
    for stage in STAGES:
        try:
            run_stage(stage, sid, model)
        except Exception as e:  # segue para a próxima etapa; o log guarda o que houve
            print(f"  falhou: {e}")
    print(f"\nPronto. Capturas em {OUT}")


if __name__ == "__main__":
    main()
