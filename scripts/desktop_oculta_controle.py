"""Controle positivo da desktop invisível (`src/sources/hidden_desktop.rs`).

Roda o teste ignorado que abre uma caixa de diálogo de verdade pela desktop `prumo_sonda` e
confere onde a janela nasceu: ela tem de existir na desktop oculta e NÃO na desktop do usuário.

    python -I scripts/desktop_oculta_controle.py
"""

import collections
import ctypes
import ctypes.wintypes as wt
import subprocess
import time
from pathlib import Path

u = ctypes.windll.user32
u.OpenDesktopW.restype = wt.HANDLE
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
DIALOGO = "#32770"


def classes_da_desktop(hdesk):
    achadas = []

    def cb(hwnd, _):
        b = ctypes.create_unicode_buffer(256)
        u.GetClassNameW(hwnd, b, 256)
        achadas.append(b.value)
        return True

    u.EnumDesktopWindows(hdesk, ENUM(cb), 0)
    return achadas


def dialogos_visiveis_na_padrao():
    n = []

    def cb(hwnd, _):
        b = ctypes.create_unicode_buffer(256)
        u.GetClassNameW(hwnd, b, 256)
        if b.value == DIALOGO and u.IsWindowVisible(hwnd):
            n.append(hwnd)
        return True

    u.EnumWindows(ENUM(cb), 0)
    return len(n)


raiz = Path(__file__).resolve().parent.parent
antes = dialogos_visiveis_na_padrao()
p = subprocess.Popen(
    ["cargo", "test", "controle_janela_nasce", "--", "--ignored"],
    cwd=raiz, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
)
na_oculta = collections.Counter()
max_padrao = 0
while p.poll() is None:
    h = u.OpenDesktopW("prumo_sonda", 0, False, 0x0100)
    if h:
        for c in classes_da_desktop(h):
            na_oculta[c] += 1
        u.CloseDesktop(h)
    max_padrao = max(max_padrao, dialogos_visiveis_na_padrao())
    time.sleep(0.05)
print(f"teste saiu com {p.returncode}")
print(f"caixas de diálogo na desktop oculta: {na_oculta[DIALOGO] > 0}")
print(f"caixas de diálogo novas na desktop do usuário: {max(0, max_padrao - antes)}")
