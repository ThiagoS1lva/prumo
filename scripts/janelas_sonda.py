"""Detecta quem abre janela (console) durante uma sondagem de cota.

Registra EVENT_OBJECT_SHOW com SetWinEventHook (amostrar a lista de janelas perde a piscada),
roda o comando dado e imprime cada janela que apareceu: classe, processo e pai.

Uso (Windows, terminal comum):
    python scripts/janelas_sonda.py claude -p /usage --output-format json --no-session-persistence --strict-mcp-config
    python scripts/janelas_sonda.py agy -p /usage --output-format json

Rode com `python -I`. Sem shell no meio: os argumentos vão literais ao processo.
"""

import ctypes
import ctypes.wintypes as wt
import subprocess
import sys
import threading
import time

user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32

EVENT_OBJECT_SHOW = 0x8002
WINEVENT_OUTOFCONTEXT = 0x0000
OBJID_WINDOW = 0
CREATE_NO_WINDOW = 0x08000000

HOOK = ctypes.WINFUNCTYPE(
    None, wt.HANDLE, wt.DWORD, wt.HWND, wt.LONG, wt.LONG, wt.DWORD, wt.DWORD
)

achados = []
inicio = time.time()


def nome_processo(pid):
    h = kernel32.OpenProcess(0x1000, False, pid)  # QUERY_LIMITED_INFORMATION
    if not h:
        return "?"
    buf = ctypes.create_unicode_buffer(520)
    n = wt.DWORD(520)
    kernel32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n))
    kernel32.CloseHandle(h)
    return buf.value.rsplit("\\", 1)[-1] or "?"


def pai(pid):
    # Snapshot de processos para achar o pai (o processo pode já ter morrido).
    class PE(ctypes.Structure):
        _fields_ = [
            ("dwSize", wt.DWORD), ("cntUsage", wt.DWORD), ("pid", wt.DWORD),
            ("heap", ctypes.c_void_p), ("mod", wt.DWORD), ("thr", wt.DWORD),
            ("ppid", wt.DWORD), ("pri", wt.LONG), ("flags", wt.DWORD),
            ("exe", ctypes.c_wchar * 260),
        ]

    snap = kernel32.CreateToolhelp32Snapshot(2, 0)
    pe = PE()
    pe.dwSize = ctypes.sizeof(PE)
    ok = kernel32.Process32FirstW(snap, ctypes.byref(pe))
    r = None
    while ok:
        if pe.pid == pid:
            r = (pe.ppid, pe.exe)
            break
        ok = kernel32.Process32NextW(snap, ctypes.byref(pe))
    kernel32.CloseHandle(snap)
    if not r:
        return "?"
    return f"{r[0]}"


def ao_mostrar(_h, _ev, hwnd, id_obj, _id_child, _thr, _ms):
    if id_obj != OBJID_WINDOW or not hwnd:
        return
    cls = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, cls, 256)
    pid = wt.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    if cls.value not in ("ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS"):
        # Janelas filhas e de sistema são ruído; só consoles interessam.
        if not user32.IsWindowVisible(hwnd) or user32.GetParent(hwnd):
            return
    titulo = ctypes.create_unicode_buffer(256)
    user32.GetWindowTextW(hwnd, titulo, 256)
    ppid = pai(pid.value)
    linha = (
        f"{time.strftime('%H:%M:%S')} +{time.time() - inicio:5.2f}s classe={cls.value} "
        f"pid={pid.value} exe={nome_processo(pid.value)} ppid={ppid} "
        f"pai={nome_processo(int(ppid)) if ppid.isdigit() else '?'} titulo={titulo.value!r}"
    )
    achados.append(linha)
    # Imediato: uma observação cortada no meio não pode perder o que já viu.
    print("JANELA", linha, flush=True)


def main():
    cmd = sys.argv[1:]
    if not cmd:
        sys.exit(__doc__)
    cb = HOOK(ao_mostrar)
    pronto = threading.Event()
    parar = threading.Event()

    def laco():
        hook = user32.SetWinEventHook(
            EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, 0, cb, 0, 0, WINEVENT_OUTOFCONTEXT
        )
        pronto.set()
        msg = wt.MSG()
        while not parar.is_set():
            if user32.PeekMessageW(ctypes.byref(msg), 0, 0, 0, 1):
                user32.TranslateMessage(ctypes.byref(msg))
                user32.DispatchMessageW(ctypes.byref(msg))
            else:
                time.sleep(0.005)
        user32.UnhookWinEvent(hook)

    t = threading.Thread(target=laco, daemon=True)
    t.start()
    pronto.wait()
    global inicio
    inicio = time.time()
    if cmd[0] == "--observar":
        # Modo passivo: vigia o sistema por N segundos (ex.: o Prumo aberto sondando sozinho).
        time.sleep(float(cmd[1]))
        saida = "observação"
    elif cmd[0] == "--controle":
        # Controle positivo: um console de verdade (sem CREATE_NO_WINDOW) tem de ser visto.
        p = subprocess.Popen(
            ["cmd", "/c", "ping -n 2 127.0.0.1 >nul"],
            creationflags=0x00000010,  # CREATE_NEW_CONSOLE
        )
        p.wait()
        saida = p.returncode
        time.sleep(1.0)
    else:
        # Mesmas condições do Prumo: sem console, stdin nulo.
        p = subprocess.Popen(
            cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, creationflags=CREATE_NO_WINDOW,
        )
        try:
            p.communicate(timeout=90)
        except subprocess.TimeoutExpired:
            p.kill()
        saida = p.returncode
        time.sleep(1.5)  # netos que sobem depois que o processo principal sai
    parar.set()
    t.join()
    print(f"comando: {' '.join(cmd)}  (saida {saida})")
    print(f"janelas vistas: {len(achados)}")
    for a in achados:
        print(" ", a)


if __name__ == "__main__":
    main()
