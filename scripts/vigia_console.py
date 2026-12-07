"""Vigia janelas e processos de console novos, para achar quem pisca um cmd.

Consulta a cada ~15 ms (um evento de janela perde consoles de vida curta) e grava só nomes de
executável, nunca linha de comando nem título: as linhas de comando dos MCPs trazem chaves de API.

    python -I scripts/vigia_console.py 900 saida.log      # 900 s

Cada linha: hora, o que apareceu, e a cadeia de pais (exe#pid). Compare a hora com a piscada.
"""

import ctypes
import ctypes.wintypes as wt
import sys
import time

u = ctypes.windll.user32
k = ctypes.windll.kernel32
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

CONSOLES = {"cmd.exe", "conhost.exe", "openconsole.exe", "powershell.exe", "pwsh.exe",
            "windowsterminal.exe", "wt.exe", "taskkill.exe", "wscript.exe", "cscript.exe"}


class PE(ctypes.Structure):
    _fields_ = [("sz", wt.DWORD), ("c", wt.DWORD), ("pid", wt.DWORD), ("h", ctypes.c_void_p),
                ("m", wt.DWORD), ("t", wt.DWORD), ("ppid", wt.DWORD), ("p", wt.LONG),
                ("f", wt.DWORD), ("exe", ctypes.c_wchar * 260)]


def processos():
    snap = k.CreateToolhelp32Snapshot(2, 0)
    pe = PE()
    pe.sz = ctypes.sizeof(PE)
    r = {}
    ok = k.Process32FirstW(snap, ctypes.byref(pe))
    while ok:
        r[pe.pid] = (pe.ppid, pe.exe.lower())
        ok = k.Process32NextW(snap, ctypes.byref(pe))
    k.CloseHandle(snap)
    return r


def cadeia(ps, pid, n=4):
    out = []
    while pid in ps and len(out) < n:
        ppid, exe = ps[pid]
        out.append(f"{exe}#{pid}")
        pid = ppid
    return " < ".join(out)


def janelas_visiveis():
    r = {}

    def cb(hwnd, _):
        if u.IsWindowVisible(hwnd) and not u.GetParent(hwnd):
            cls = ctypes.create_unicode_buffer(128)
            u.GetClassNameW(hwnd, cls, 128)
            pid = wt.DWORD()
            u.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            r[hwnd] = (cls.value, pid.value)
        return True

    u.EnumWindows(ENUM(cb), 0)
    return r


def main():
    segundos = float(sys.argv[1])
    log = open(sys.argv[2], "a", encoding="utf-8", buffering=1)
    ps_vistos = set(processos())
    jan_vistas = set(janelas_visiveis())
    fim = time.time() + segundos
    print("vigiando", segundos, "s ->", sys.argv[2], flush=True)
    while time.time() < fim:
        ps = processos()
        hora = time.strftime("%H:%M:%S") + f".{int(time.time() * 1000) % 1000:03d}"
        for pid, (ppid, exe) in ps.items():
            if pid not in ps_vistos:
                ps_vistos.add(pid)
                if exe in CONSOLES:
                    log.write(f"{hora} PROC {cadeia(ps, pid)}\n")
        for hwnd, (cls, pid) in janelas_visiveis().items():
            if hwnd not in jan_vistas:
                jan_vistas.add(hwnd)
                exe = ps.get(pid, (0, "?"))[1]
                if cls in ("ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS") or exe in CONSOLES:
                    log.write(f"{hora} JANELA classe={cls} {cadeia(ps, pid)}\n")
        time.sleep(0.015)
    log.write("fim\n")


main()
