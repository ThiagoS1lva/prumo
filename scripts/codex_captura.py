"""Captura real dos pedidos do `codex app-server` ao usuário (aprovação, edição, pergunta).

Roda o `codex app-server` (JSON-RPC por stdio) numa pasta temporária, responde aos pedidos do
servidor como o Prumo faria e grava o protocolo em NDJSON (ida e volta) fora do repositório,
em %LOCALAPPDATA%\\prumo\\codex-captura\\<etapa>.ndjson. Cada etapa é 1 turno curto de modelo
(gasta cota do Codex: use um modelo barato com --model).

    python -I scripts/codex_captura.py modelos
    python -I scripts/codex_captura.py comando --model <id>
    python -I scripts/codex_captura.py comando-negado --model <id>
    python -I scripts/codex_captura.py edicao --model <id>
    python -I scripts/codex_captura.py pergunta --model <id>

    modelos         só lista os modelos (model/list); não gasta cota
    comando         `item/commandExecution/requestApproval` respondido com `accept`
    comando-negado  o mesmo pedido respondido com `decline`
    edicao          `item/fileChange/requestApproval` respondido com `accept`
    pergunta        `item/tool/requestUserInput` (EXPERIMENTAL: exige `experimentalApi` e o
                    modo de colaboração `plan`); responde a primeira opção de cada pergunta

Se o modelo não pedir aprovação (o Codex às vezes executa sem perguntar), a etapa termina sem
o pedido e avisa. O que não aparece (permissões extras e elicitação de MCP) depende do modelo e
do servidor MCP: não há etapa para eles.

Nunca lê o ~/.codex/auth.json. Antes de comitar a saída como fixture em
tests/fixtures/codex/, troque caminhos e IDs por valores genéricos.
"""

import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

OUT = Path(os.environ["LOCALAPPDATA"]) / "prumo" / "codex-captura"
TURN_TIMEOUT = 240

PROMPTS = {
    "comando": "Rode o comando `echo ola-prumo` no shell e diga a saída em uma frase.",
    "comando-negado": "Rode o comando `echo ola-prumo` no shell e diga a saída em uma frase.",
    "edicao": "Crie o arquivo ola.txt com o texto 'oi' e responda só 'feito'.",
    "pergunta": (
        "Antes de qualquer outra coisa, use a ferramenta request_user_input com uma pergunta de "
        "múltipla escolha ('Qual cor?', opções Azul e Verde). Depois repita a resposta em uma frase."
    ),
}


def find_codex() -> str:
    home = Path.home() / ".codex" / ".sandbox-bin" / "codex.exe"
    return shutil.which("codex") or (str(home) if home.exists() else "codex")


class Client:
    def __init__(self, stage: str, cwd: str):
        OUT.mkdir(parents=True, exist_ok=True)
        self.log = open(OUT / f"{stage}.ndjson", "w", encoding="utf-8")
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            [find_codex(), "app-server"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
        )
        self.q: "queue.Queue[dict | None]" = queue.Queue()
        self.next_id = 0
        threading.Thread(target=self._read, daemon=True).start()
        threading.Thread(target=self._err, daemon=True).start()

    def _log(self, direction, msg):
        rec = {"t": int((time.monotonic() - self.t0) * 1000), "dir": direction, "msg": msg}
        self.log.write(json.dumps(rec, ensure_ascii=False) + "\n")
        self.log.flush()

    def _read(self):
        for raw in self.proc.stdout:
            line = raw.decode("utf-8", "replace").strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                self._log("in-raw", line)
                continue
            self._log("in", msg)
            self.q.put(msg)
        self.q.put(None)

    def _err(self):
        for raw in self.proc.stderr:
            self._log("err", raw.decode("utf-8", "replace").rstrip())

    def send(self, msg):
        self._log("out", msg)
        self.proc.stdin.write((json.dumps(msg, ensure_ascii=False) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        self.send({"id": self.next_id, "method": method, "params": params})
        return self.next_id

    def notify(self, method, params):
        self.send({"method": method, "params": params})

    def wait_response(self, req_id, timeout=60):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                msg = self.q.get(timeout=0.5)
            except queue.Empty:
                continue
            if msg is None:
                raise RuntimeError("o codex encerrou")
            if msg.get("id") == req_id and "method" not in msg:
                if "error" in msg:
                    raise RuntimeError(f"erro em {req_id}: {msg['error']}")
                return msg.get("result", {})
        raise TimeoutError(f"sem resposta para {req_id}")

    def call(self, method, params, timeout=60):
        return self.wait_response(self.request(method, params), timeout)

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


def start(stage: str, cwd: str, experimental: bool = False) -> Client:
    c = Client(stage, cwd)
    params = {"clientInfo": {"name": "prumo-captura", "title": "Prumo captura", "version": "0.0.0"}}
    if experimental:
        params["capabilities"] = {"experimentalApi": True}
    c.call("initialize", params, timeout=30)
    c.notify("initialized", {})
    return c


def list_models():
    cwd = tempfile.mkdtemp(prefix="prumo-codex-")
    c = start("modelos", cwd)
    try:
        res = c.call("model/list", {})
        for m in res.get("data", []):
            print(m.get("id"), "(padrão)" if m.get("isDefault") else "", m.get("displayName", ""))
    finally:
        c.close()


def answer_request(stage: str, msg: dict) -> dict:
    method = msg["method"]
    params = msg.get("params", {})
    if method in ("item/commandExecution/requestApproval", "item/fileChange/requestApproval"):
        decision = "decline" if stage == "comando-negado" else "accept"
        print(f"  {method} -> {decision}")
        return {"decision": decision}
    if method == "item/tool/requestUserInput":
        answers = {}
        for q in params.get("questions", []):
            options = q.get("options") or []
            answers[q["id"]] = {"answers": [options[0]["label"] if options else "ok"]}
        print(f"  {method} -> {answers}")
        return {"answers": answers}
    print(f"  pedido não tratado: {method} (recusado)")
    return {}


def run_turn(stage: str, model: str):
    cwd = tempfile.mkdtemp(prefix="prumo-codex-")
    experimental = stage == "pergunta"
    c = start(stage, cwd, experimental)
    seen = False
    try:
        thread = c.call(
            "thread/start",
            {
                "cwd": cwd,
                "approvalPolicy": "untrusted",
                "sandbox": "workspace-write",
                "model": model,
            },
            timeout=60,
        )
        thread_id = (thread.get("thread") or thread)["id"]
        params = {
            "threadId": thread_id,
            "input": [{"type": "text", "text": PROMPTS[stage], "text_elements": []}],
            "approvalPolicy": "untrusted",
            "model": model,
        }
        if stage == "pergunta":
            params["collaborationMode"] = {
                "mode": "plan",
                "settings": {"model": model, "reasoning_effort": None, "developer_instructions": None},
            }
        req = c.request("turn/start", params)
        end = time.monotonic() + TURN_TIMEOUT
        while time.monotonic() < end:
            try:
                msg = c.q.get(timeout=0.5)
            except queue.Empty:
                continue
            if msg is None:
                raise RuntimeError("o codex encerrou")
            if "method" in msg and "id" in msg:
                seen = True
                result = answer_request(stage, msg)
                c.send({"id": msg["id"], "result": result})
            elif msg.get("method") == "turn/completed":
                break
            elif msg.get("id") == req and "error" in msg:
                raise RuntimeError(f"turn/start falhou: {msg['error']}")
        else:
            print("  tempo esgotado esperando o fim do turno")
    finally:
        c.close()
        shutil.rmtree(cwd, ignore_errors=True)
    print(f"gravado em {OUT / (stage + '.ndjson')}")
    if not seen:
        print("AVISO: o servidor não fez nenhum pedido nesta etapa (o modelo não pediu).")


def main():
    args = sys.argv[1:]
    if not args or args[0] not in ("modelos", *PROMPTS):
        print(__doc__)
        sys.exit(2)
    if args[0] == "modelos":
        list_models()
        return
    if "--model" not in args or args.index("--model") + 1 >= len(args):
        print("Informe o modelo: --model <id> (veja `modelos`).")
        sys.exit(2)
    run_turn(args[0], args[args.index("--model") + 1])


if __name__ == "__main__":
    main()
