//! Roda um processo numa desktop invisível do Windows (`CreateDesktopW`).
//!
//! O `agy -p /usage` sobe os MCPs do usuário (`cmd /c npx ...`) e cada um ganha um console com
//! janela, que pisca por ~0,5 s a cada sondagem. Os descendentes herdam a desktop do processo
//! (`lpDesktop`), então qualquer janela que eles abram nasce numa desktop que ninguém vê. A desktop
//! da *thread* (`SetThreadDesktop`) não vale: o filho usa a do processo, daí o `CreateProcessW`.

use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::probe::{CREATE_NO_WINDOW, ProbeOutput, SpawnError};

type Handle = *mut c_void;

const GENERIC_ALL: u32 = 0x1000_0000;
const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
const HANDLE_FLAG_INHERIT: u32 = 1;
const GENERIC_READ_WRITE: u32 = 0xC000_0000;
const FILE_SHARE_RW: u32 = 3;
const OPEN_EXISTING: u32 = 3;
const WAIT_TIMEOUT: u32 = 0x102;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
const DESKTOP_NAME: &str = "prumo_sonda";

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[repr(C)]
struct StartupInfo {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_chars: u32,
    y_chars: u32,
    fill: u32,
    flags: u32,
    show: u16,
    reserved2: u16,
    reserved2_ptr: *mut u8,
    std_in: Handle,
    std_out: Handle,
    std_err: Handle,
}

#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    pid: u32,
    thread_id: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: *mut c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn CreatePipe(
        read: *mut Handle,
        write: *mut Handle,
        sa: *const SecurityAttributes,
        size: u32,
    ) -> i32;
    fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *const SecurityAttributes,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn CreateProcessW(
        app: *const u16,
        command_line: *mut u16,
        process_sa: *const SecurityAttributes,
        thread_sa: *const SecurityAttributes,
        inherit: i32,
        flags: u32,
        env: *const c_void,
        cwd: *const u16,
        startup: *const StartupInfo,
        info: *mut ProcessInformation,
    ) -> i32;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn GetExitCodeProcess(handle: Handle, code: *mut u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateDesktopW(
        name: *const u16,
        device: *const u16,
        devmode: *const c_void,
        flags: u32,
        access: u32,
        sa: *const SecurityAttributes,
    ) -> Handle;
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// A desktop vive até o fim do processo; o `usize` evita o `Send` do ponteiro.
fn desktop_name() -> Option<&'static str> {
    static DESKTOP: OnceLock<bool> = OnceLock::new();
    let ok = *DESKTOP.get_or_init(|| {
        let name = wide(DESKTOP_NAME.as_ref());
        // SAFETY: nome terminado em zero; os demais argumentos opcionais são nulos.
        let handle = unsafe {
            CreateDesktopW(
                name.as_ptr(),
                null_mut(),
                null_mut(),
                0,
                GENERIC_ALL,
                null_mut(),
            )
        };
        !handle.is_null()
    });
    ok.then_some(DESKTOP_NAME)
}

/// Aspas de argumento no formato de `CommandLineToArgvW`.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Ambiente do processo atual mais `extra`, no formato do `CreateProcessW` (`A=b\0C=d\0\0`).
/// Variáveis com o mesmo nome (sem diferenciar maiúsculas) são substituídas.
fn environment_block(extra: &[(&str, &std::ffi::OsStr)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (key, value) in std::env::vars_os() {
        let overridden = extra
            .iter()
            .any(|(k, _)| key.to_string_lossy().eq_ignore_ascii_case(k));
        if overridden {
            continue;
        }
        block.extend(key.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    for (key, value) in extra {
        block.extend(key.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn close(handle: Handle) {
    if !handle.is_null() {
        // SAFETY: handle válido e ainda aberto, fechado uma única vez por quem o criou.
        unsafe { CloseHandle(handle) };
    }
}

/// Outro processo iniciado em paralelo pode herdar a escrita e manter o pipe aberto
/// por toda a sessão. Lê só o que já chegou, sem depender do fim de arquivo.
fn drain_available(pipe: &mut File, bytes: &mut Vec<u8>) -> std::io::Result<()> {
    let mut available = 0;
    // SAFETY: o File mantém o handle vivo e só pedimos a contagem de bytes.
    let ok = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::BrokenPipe {
            return Ok(());
        }
        return Err(err);
    }
    // Somos o único leitor desta ponta.
    if available > 0 {
        pipe.take(u64::from(available)).read_to_end(bytes)?;
    }
    Ok(())
}

/// `None` quando não deu para criar a desktop ou o processo: quem chama cai no caminho normal.
pub fn run(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
) -> Option<Result<ProbeOutput, SpawnError>> {
    let desktop = desktop_name()?;
    let inheritable = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: null_mut(),
        inherit: 1,
    };
    let (mut out_r, mut out_w, mut err_r, mut err_w) =
        (null_mut(), null_mut(), null_mut(), null_mut());
    // SAFETY: ponteiros para variáveis locais vivas; as pontas de leitura deixam de ser herdadas.
    unsafe {
        if CreatePipe(&mut out_r, &mut out_w, &inheritable, 0) == 0 {
            return None;
        }
        if CreatePipe(&mut err_r, &mut err_w, &inheritable, 0) == 0 {
            close(out_r);
            close(out_w);
            return None;
        }
        SetHandleInformation(out_r, HANDLE_FLAG_INHERIT, 0);
        SetHandleInformation(err_r, HANDLE_FLAG_INHERIT, 0);
    }
    let nul = wide("NUL".as_ref());
    // SAFETY: caminho terminado em zero; handle devolvido é herdável.
    let std_in = unsafe {
        CreateFileW(
            nul.as_ptr(),
            GENERIC_READ_WRITE,
            FILE_SHARE_RW,
            &inheritable,
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };

    let mut command_line = std::iter::once(quote(binary))
        .chain(args.iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    command_line.push('\0');
    let mut command_line: Vec<u16> = command_line.encode_utf16().collect();
    let mut desktop_w = wide(format!("winsta0\\{desktop}").as_ref());
    let cwd_w = wide(cwd.as_os_str());
    let environment = environment_block(envs);
    let startup = StartupInfo {
        cb: std::mem::size_of::<StartupInfo>() as u32,
        reserved: null_mut(),
        desktop: desktop_w.as_mut_ptr(),
        title: null_mut(),
        x: 0,
        y: 0,
        x_size: 0,
        y_size: 0,
        x_chars: 0,
        y_chars: 0,
        fill: 0,
        flags: STARTF_USESTDHANDLES,
        show: 0,
        reserved2: 0,
        reserved2_ptr: null_mut(),
        std_in,
        std_out: out_w,
        std_err: err_w,
    };
    let mut info = ProcessInformation {
        process: null_mut(),
        thread: null_mut(),
        pid: 0,
        thread_id: 0,
    };
    // SAFETY: todos os buffers (linha de comando mutável, desktop, cwd) vivem até o retorno.
    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            cwd_w.as_ptr(),
            &startup,
            &mut info,
        )
    };
    // O filho já tem as pontas de escrita; as nossas precisam fechar para o pipe chegar ao fim.
    close(out_w);
    close(err_w);
    close(std_in);
    if created == 0 {
        close(out_r);
        close(err_r);
        return None;
    }
    crate::process_job::attach_handle(info.process);
    close(info.thread);

    // SAFETY: handles de leitura próprios; o `File` passa a ser o dono e os fecha.
    let (mut out_file, mut err_file) =
        unsafe { (File::from_raw_handle(out_r), File::from_raw_handle(err_r)) };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let started = Instant::now();
    loop {
        // SAFETY: handle de processo válido até o `close` abaixo.
        let status = unsafe { WaitForSingleObject(info.process, 10) };
        // A última leitura precisa acontecer depois de observar a saída do filho.
        if let Err(e) = drain_available(&mut out_file, &mut out)
            .and_then(|_| drain_available(&mut err_file, &mut err))
        {
            if status == WAIT_TIMEOUT {
                super::probe::kill_tree_pid(info.pid);
            }
            close(info.process);
            return Some(Err(SpawnError::Other(e.to_string())));
        }
        if status != WAIT_TIMEOUT {
            break;
        }
        if started.elapsed() > timeout {
            super::probe::kill_tree_pid(info.pid);
            close(info.process);
            return Some(Err(SpawnError::Timeout(timeout)));
        }
    }
    let mut code = 0u32;
    // SAFETY: processo já terminou; `code` é uma variável local.
    let got_code = unsafe { GetExitCodeProcess(info.process, &mut code) } != 0;
    close(info.process);
    let stdout = String::from_utf8_lossy(&out).into_owned();
    let stderr = String::from_utf8_lossy(&err).into_owned();
    let code = got_code.then_some(code as i32);
    Some(Ok(ProbeOutput {
        code,
        success: code == Some(0),
        stdout,
        stderr,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspas_seguem_a_regra_do_windows() {
        assert_eq!(quote("-p"), "-p");
        assert_eq!(quote("/usage"), "/usage");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote("c:\\x y\\"), "\"c:\\x y\\\\\"");
    }

    #[test]
    fn roda_na_desktop_oculta_e_captura_saida_e_codigo() {
        let dir = std::env::temp_dir();
        let out = run(
            "cmd",
            &["/c", "echo oi& exit 3"],
            &dir,
            &[],
            Duration::from_secs(20),
        )
        .expect("desktop e processo criados")
        .unwrap();
        assert_eq!(out.stdout.trim(), "oi");
        assert_eq!(out.code, Some(3));
        assert!(!out.success);
    }

    #[test]
    fn variaveis_extras_chegam_ao_processo() {
        let out = run(
            "cmd",
            &["/c", "echo %PRUMO_TESTE_AMBIENTE%"],
            &std::env::temp_dir(),
            &[("PRUMO_TESTE_AMBIENTE", "valor-exemplo".as_ref())],
            Duration::from_secs(20),
        )
        .expect("desktop e processo criados")
        .unwrap();
        assert_eq!(out.stdout.trim(), "valor-exemplo");
    }

    #[test]
    fn drena_as_duas_saidas_maiores_que_o_pipe() {
        let out = run(
            "cmd",
            &[
                "/d",
                "/c",
                "for /L %i in (1,1,1500) do @(echo linha%i & echo erro%i 1>&2)",
            ],
            &std::env::temp_dir(),
            &[],
            Duration::from_secs(10),
        )
        .expect("processo criado")
        .unwrap();
        assert_eq!(out.stdout.lines().count(), 1500);
        assert_eq!(out.stderr.lines().count(), 1500);
    }

    #[test]
    fn entrega_saida_mesmo_com_neto_segurando_os_pipes() {
        let started = Instant::now();
        let out = run(
            "cmd",
            &[
                "/d",
                "/c",
                "start /b ping -n 7 127.0.0.1 >nul & echo pronto",
            ],
            &std::env::temp_dir(),
            &[],
            Duration::from_secs(3),
        )
        .expect("processo criado")
        .unwrap();
        assert_eq!(out.stdout.trim(), "pronto");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn estourar_o_prazo_encerra_a_arvore() {
        let started = Instant::now();
        let r = run(
            "cmd",
            &["/c", "ping -n 30 127.0.0.1"],
            &std::env::temp_dir(),
            &[],
            Duration::from_millis(500),
        )
        .expect("processo criado");
        assert_eq!(
            r.unwrap_err(),
            SpawnError::Timeout(Duration::from_millis(500))
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Controle manual (`scripts/desktop_oculta_controle.py`): abre uma caixa de diálogo de verdade
    /// e a deixa viva por alguns segundos, para conferir em que desktop ela nasce.
    #[test]
    #[ignore = "abre uma janela de verdade; veja scripts/desktop_oculta_controle.py"]
    fn controle_janela_nasce_na_desktop_oculta() {
        let script = "Add-Type -AssemblyName System.Windows.Forms;                       [void][System.Windows.Forms.MessageBox]::Show('controle')";
        let r = run(
            "powershell",
            &["-NoProfile", "-Command", script],
            &std::env::temp_dir(),
            &[],
            Duration::from_secs(8),
        )
        .expect("processo criado");
        assert!(matches!(r, Err(SpawnError::Timeout(_))));
    }
}
