"""Verifica quais diretórios de skills `claude` e `codex` leem em pastas isoladas (Etapa 0).

Cada CLI roda com a configuração numa pasta temporária (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
`USERPROFILE`/`HOME`) e 0 tokens (apenas `initialize` do Claude e `skills/list` do Codex).
No começo e no fim o script compara a lista de pastas reais de skills do usuário para garantir
que nada foi alterado fora do diretório temporário.

    python scripts/skills_cli_teste.py

Sai com código 1 se alguma verificação falhar ou se alguma pasta real for alterada.
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HOME = Path.home()
TIMEOUT = 30
CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)

failures: list[str] = []


def check(label: str, ok: bool, detail: str = "") -> None:
    print(f"  [{'ok' if ok else 'FALHOU'}] {label}" + (f": {detail}" if detail else ""))
    if not ok:
        failures.append(label)


def note(label: str, value: object) -> None:
    print(f"  [info] {label}: {value}")


def write_skill(base_dir: Path, folder: str, name: str, extra_file: bool = False) -> Path:
    skill_dir = base_dir / folder
    skill_dir.mkdir(parents=True, exist_ok=True)
    content = (
        "---\n"
        f"name: {name}\n"
        f'description: "Skill de teste isolado ({name})."\n'
        'argument-hint: "[alvo]"\n'
        "custom-extra: valor-extra\n"
        "---\n\n"
        f"# {name}\n\nInstruções de teste.\n"
    )
    (skill_dir / "SKILL.md").write_text(content, encoding="utf-8")
    if extra_file:
        scripts_dir = skill_dir / "scripts"
        scripts_dir.mkdir(exist_ok=True)
        (scripts_dir / "helper.txt").write_text("anexo de teste\n", encoding="utf-8")
    return skill_dir


def dir_fingerprint(path: Path) -> str:
    if not path.exists():
        return "ausente"
    h = hashlib.sha256()
    for p in sorted(path.rglob("*")):
        rel = str(p.relative_to(path)).encode("utf-8")
        h.update(rel)
        if p.is_file():
            h.update(p.read_bytes())
    return h.hexdigest()[:16]


def real_skill_dirs_snapshot() -> dict[str, str]:
    claude_dir = Path(os.environ.get("CLAUDE_CONFIG_DIR") or (HOME / ".claude"))
    codex_home = Path(os.environ.get("CODEX_HOME") or (HOME / ".codex"))
    dirs = {
        "claude_skills": claude_dir / "skills",
        "agents_skills": HOME / ".agents" / "skills",
        "gemini_skills": HOME / ".gemini" / "config" / "skills",
        "codex_skills": codex_home / "skills",
    }
    return {k: dir_fingerprint(v) for k, v in dirs.items()}


def isolated_env(root: Path) -> dict[str, str]:
    env = dict(os.environ)
    env.update(
        CLAUDE_CONFIG_DIR=str(root / "claude"),
        CODEX_HOME=str(root / "codex"),
        USERPROFILE=str(root / "home"),
        HOME=str(root / "home"),
    )
    return env


def probe_claude(env: dict[str, str], cwd: Path) -> list[str]:
    binary = shutil.which("claude")
    if not binary:
        raise RuntimeError("claude não encontrado no PATH")
    proc = subprocess.Popen(
        [
            binary,
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
        ],
        env=env,
        cwd=str(cwd),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        creationflags=CREATE_NO_WINDOW,
    )
    assert proc.stdin and proc.stdout
    req = json.dumps({
        "type": "control_request",
        "request_id": "prumo-skill-probe",
        "request": {"subtype": "initialize"},
    })
    proc.stdin.write(req + "\n")
    proc.stdin.flush()

    names: list[str] = []
    try:
        for line in proc.stdout:
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if (
                msg.get("type") == "control_response"
                and msg.get("response", {}).get("request_id") == "prumo-skill-probe"
            ):
                cmds = msg.get("response", {}).get("response", {}).get("commands", [])
                names = [c.get("name", "") for c in cmds if isinstance(c, dict)]
                break
    finally:
        proc.stdin.close()
        proc.kill()
        proc.wait(timeout=10)
    return names


def probe_codex(env: dict[str, str], cwd: Path) -> tuple[list[dict], list[dict]]:
    binary = shutil.which("codex")
    if not binary:
        fallback = HOME / ".codex" / ".sandbox-bin" / "codex.exe"
        binary = str(fallback) if fallback.exists() else None
    if not binary:
        raise RuntimeError("codex não encontrado")

    proc = subprocess.Popen(
        [binary, "app-server"],
        env=env,
        cwd=str(cwd),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        creationflags=CREATE_NO_WINDOW,
    )
    assert proc.stdin and proc.stdout

    def send(obj: dict) -> None:
        proc.stdin.write(json.dumps(obj) + "\n")
        proc.stdin.flush()

    send({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"clientInfo": {"name": "prumo-skill-test", "version": "0.0.1"}},
    })

    skills: list[dict] = []
    errors: list[dict] = []
    try:
        for line in proc.stdout:
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if msg.get("id") == 1:
                send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
                send({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "skills/list",
                    "params": {"cwds": [str(cwd)]},
                })
            elif msg.get("id") == 2:
                data = msg.get("result", {}).get("data", [])
                for entry in data:
                    skills.extend(entry.get("skills", []))
                    errors.extend(entry.get("errors", []))
                break
    finally:
        proc.stdin.close()
        proc.kill()
        proc.wait(timeout=10)
    return skills, errors


def main() -> int:
    before = real_skill_dirs_snapshot()

    with tempfile.TemporaryDirectory(
        prefix="prumo-skills-teste-", ignore_cleanup_errors=True
    ) as tmp:
        root = Path(tmp)
        home = root / "home"
        cwd = root / "projeto-exemplo"
        (root / "claude").mkdir()
        (root / "codex").mkdir()
        home.mkdir()
        cwd.mkdir()

        # Globais
        write_skill(root / "claude" / "skills", "skill-claude-global", "skill-claude-global", extra_file=True)
        write_skill(root / "codex" / "skills", "skill-codex-global", "skill-codex-global", extra_file=True)
        write_skill(home / ".agents" / "skills", "skill-agents-global", "skill-agents-global")

        # Projeto
        write_skill(cwd / ".claude" / "skills", "skill-claude-proj", "skill-claude-proj")
        write_skill(cwd / ".codex" / "skills", "skill-codex-proj", "skill-codex-proj")
        write_skill(cwd / ".agents" / "skills", "skill-agents-proj", "skill-agents-proj")

        env = isolated_env(root)

        print("Claude (initialize, 0 tokens)")
        try:
            claude_cmds = probe_claude(env, cwd)
            note("total de comandos/skills", len(claude_cmds))
            check("lê <CLAUDE_CONFIG_DIR>/skills (com anexo e campo extra)", "skill-claude-global" in claude_cmds)
            check("lê <cwd>/.claude/skills", "skill-claude-proj" in claude_cmds)
            note("lê ~/.agents/skills nativamente?", "skill-agents-global" in claude_cmds)
            note("lê <cwd>/.agents/skills nativamente?", "skill-agents-proj" in claude_cmds)
        except Exception as exc:
            check("probe claude", False, str(exc))

        print("Codex (app-server skills/list, 0 tokens)")
        try:
            codex_skills, codex_errors = probe_codex(env, cwd)
            codex_names = {s.get("name"): s for s in codex_skills}
            note("skills retornadas", sorted(codex_names.keys()))
            if codex_errors:
                note("erros de carga", codex_errors)
            note("lê <CODEX_HOME>/skills?", "skill-codex-global" in codex_names)
            note("lê ~/.agents/skills nativamente?", "skill-agents-global" in codex_names)
            note("lê <cwd>/.codex/skills?", "skill-codex-proj" in codex_names)
            note("lê <cwd>/.agents/skills nativamente?", "skill-agents-proj" in codex_names)
            check(
                "Codex descobriu pelo menos uma skill isolada",
                bool(set(codex_names) & {"skill-codex-global", "skill-agents-global", "skill-codex-proj", "skill-agents-proj"}),
            )
        except Exception as exc:
            check("probe codex", False, str(exc))

    after = real_skill_dirs_snapshot()
    print("Integridade das pastas reais")
    check("pastas reais de skills inalteradas", before == after, f"antes={before} depois={after}" if before != after else "ok")

    if failures:
        print(f"\nFALHAS ({len(failures)}): {', '.join(failures)}")
        return 1
    print("\nTudo verificado com sucesso.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
