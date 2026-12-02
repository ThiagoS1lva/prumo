"""Troca o config.toml do Prumo por um de teste e restaura depois.

Antes de clicar ou digitar no app (teste pela interface), rode `python scripts/config_teste.py usar`:
o config real vai para `config.toml.bak` e entra um com só a pasta descartável
`%LOCALAPPDATA%\\prumo\\teste-ui` e o haiku como modelo. No fim, `python scripts/config_teste.py restaurar`.
`status` mostra qual config está ativo. Feche o Prumo antes de trocar: ele regrava o config ao sair.
"""

import os
import shutil
import sys
import tomllib
from pathlib import Path

DIR = Path(os.environ["APPDATA"]) / "prumo"
CONFIG = DIR / "config.toml"
BACKUP = DIR / "config.toml.bak"
PASTA = Path(os.environ["LOCALAPPDATA"]) / "prumo" / "teste-ui"
MARCA = "# config de teste (scripts/config_teste.py)"

TESTE = f"""{MARCA}
refresh_minutes = 5
notifications = false
idle_minutes = 15
last_provider = "claude"
permission_mode = "default"
model = "haiku"
agy_permission_mode = "default"
show_thinking = true
manual_project_order = true

[[projeto]]
path = '{PASTA}'
collapsed = false
"""


def em_teste() -> bool:
    """O config ativo é o de teste se a única pasta dele for a descartável. Não dá para usar só a
    marca no topo: o Prumo regrava o config (sem comentários) quando algo muda."""
    if not CONFIG.exists():
        return False
    try:
        dados = tomllib.loads(CONFIG.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError:
        return False
    pastas = [Path(p.get("path", "")) for p in dados.get("projeto", [])]
    return pastas == [PASTA]


def usar() -> None:
    if em_teste():
        print("o config de teste já está ativo")
        return
    if BACKUP.exists():
        sys.exit(f"{BACKUP} já existe; restaure ou confira antes de sobrescrever")
    PASTA.mkdir(parents=True, exist_ok=True)
    leia = PASTA / "LEIA.md"
    if not leia.exists():
        leia.write_text("Pasta descartável para testar o Prumo pela interface.\n", encoding="utf-8")
    if CONFIG.exists():
        shutil.copy2(CONFIG, BACKUP)
    CONFIG.write_text(TESTE, encoding="utf-8")
    print(f"config de teste ativo; backup em {BACKUP}")


def restaurar() -> None:
    if not BACKUP.exists():
        sys.exit("não há backup para restaurar")
    if CONFIG.exists() and not em_teste():
        sys.exit(f"{CONFIG} não é o config de teste; nada foi trocado")
    shutil.move(BACKUP, CONFIG)
    print("config real restaurado")


def status() -> None:
    print("teste" if em_teste() else "real", f"(backup: {'sim' if BACKUP.exists() else 'não'})")


if __name__ == "__main__":
    acoes = {"usar": usar, "restaurar": restaurar, "status": status}
    if len(sys.argv) != 2 or sys.argv[1] not in acoes:
        sys.exit("uso: python scripts/config_teste.py usar|restaurar|status")
    acoes[sys.argv[1]]()
