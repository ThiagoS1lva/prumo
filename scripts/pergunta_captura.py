"""Captura real de AskUserQuestion e ExitPlanMode no `claude` (stream-json).

Roda o `claude` com o haiku numa pasta temporária, sem gravar sessão e sem MCPs, responde ao
pedido `can_use_tool` como o Prumo faria e salva o protocolo em NDJSON. Gasta poucos tokens.

    python -I scripts/pergunta_captura.py pergunta saida.ndjson
    python -I scripts/pergunta_captura.py plano saida.ndjson
    python -I scripts/pergunta_captura.py plano-edicoes saida.ndjson
    python -I scripts/pergunta_captura.py plano-negado saida.ndjson

Antes de comitar a saída como fixture, troque caminhos e IDs por valores genéricos.
"""

import json
import subprocess
import sys
import tempfile
import threading
import queue
import time

PROMPTS = {
    "pergunta": (
        "default",
        "Use a ferramenta AskUserQuestion agora, sem fazer mais nada antes, com duas perguntas: "
        "1) 'Qual cor?' (header 'Cor', opções Azul e Verde, escolha única) e "
        "2) 'Quais frutas?' (header 'Frutas', opções Maçã, Pera e Uva, multiSelect true). "
        "Depois de receber as respostas, repita exatamente o que respondi numa frase curta.",
    ),
    "plano": (
        "plan",
        "Planeje criar um arquivo ola.txt com o texto 'oi'. Não leia nada, apresente o plano "
        "em duas linhas com ExitPlanMode imediatamente. Depois de aprovado, não crie o arquivo, "
        "só responda 'aprovado'.",
    ),
    "plano-edicoes": (
        "plan",
        "Planeje criar um arquivo ola.txt com o texto 'oi'. Não leia nada, apresente o plano "
        "em duas linhas com ExitPlanMode imediatamente. Depois de aprovado, não crie o arquivo, "
        "só responda 'aprovado'.",
    ),
    "plano-negado": (
        "plan",
        "Planeje criar um arquivo ola.txt com o texto 'oi'. Não leia nada, apresente o plano "
        "em duas linhas com ExitPlanMode imediatamente.",
    ),
}


def main() -> None:
    kind, out_path = sys.argv[1], sys.argv[2]
    mode, prompt = PROMPTS[kind]
    cwd = tempfile.mkdtemp(prefix="prumo-pergunta-")
    proc = subprocess.Popen(
        [
            "claude", "-p",
            "--input-format", "stream-json", "--output-format", "stream-json",
            "--verbose", "--permission-prompt-tool", "stdio",
            "--permission-mode", mode, "--model", "haiku",
            "--no-session-persistence", "--strict-mcp-config",
        ],
        cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        text=True, encoding="utf-8",
    )
    lines: "queue.Queue[str | None]" = queue.Queue()

    def reader() -> None:
        for line in proc.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=reader, daemon=True).start()

    def send(obj: dict) -> None:
        proc.stdin.write(json.dumps(obj, ensure_ascii=False) + "\n")
        proc.stdin.flush()

    send({"type": "control_request", "request_id": "init-1", "request": {"subtype": "initialize"}})
    send({
        "type": "user",
        "message": {"role": "user", "content": prompt},
        "parent_tool_use_id": None,
        "session_id": "",
    })

    deadline = time.time() + 180
    with open(out_path, "w", encoding="utf-8") as out:
        while time.time() < deadline:
            try:
                line = lines.get(timeout=5)
            except queue.Empty:
                continue
            if line is None:
                break
            out.write(line)
            v = json.loads(line)
            if v.get("type") == "control_request" and v["request"].get("subtype") == "can_use_tool":
                req = v["request"]
                tool, inp = req["tool_name"], req["input"]
                if tool == "AskUserQuestion":
                    answers = {}
                    for q in inp["questions"]:
                        labels = [o["label"] for o in q["options"]]
                        answers[q["question"]] = (
                            ", ".join(labels[:2]) if q.get("multiSelect") else labels[-1]
                        )
                    resp = {"behavior": "allow", "updatedInput": {**inp, "answers": answers}}
                elif tool == "ExitPlanMode" and kind == "plano-negado":
                    resp = {
                        "behavior": "deny",
                        "message": "O usuário quer continuar planejando: use o texto 'tchau'.",
                    }
                elif tool == "ExitPlanMode" and kind == "plano-edicoes":
                    resp = {
                        "behavior": "allow",
                        "updatedInput": inp,
                        "updatedPermissions": [
                            {"type": "setMode", "mode": "acceptEdits", "destination": "session"}
                        ],
                    }
                else:
                    resp = {"behavior": "allow", "updatedInput": inp}
                answer = {
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": v["request_id"],
                        "response": resp,
                    },
                }
                out.write("// resposta do Prumo: " + json.dumps(answer, ensure_ascii=False) + "\n")
                send(answer)
            if v.get("type") == "result":
                break
    proc.stdin.close()
    proc.kill()
    print("cwd:", cwd)


if __name__ == "__main__":
    main()
