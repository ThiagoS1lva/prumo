//! Comando local hospedado na pseudoconsole do Windows.

use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, select_biased, unbounded};
use eframe::egui;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use crate::i18n::Language;

const SCROLLBACK: usize = 2_000;

#[derive(Clone)]
pub(crate) enum Status {
    Starting,
    Running,
    Stopping,
    Exited(u32),
    Failed(String),
}

impl Status {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }
}

struct State {
    parser: vt100::Parser<Replies>,
    status: Status,
}

struct Replies(Sender<Vec<u8>>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        intermediate: Option<u8>,
        params: &[&[u16]],
        action: char,
    ) {
        // O ConPTY pede a posição do cursor para poder iniciar a sessão.
        let reply = match (prefix, intermediate, action, params) {
            (None, None, 'n', [[6]]) => {
                let (row, col) = screen.cursor_position();
                format!("\x1b[{};{}R", row + 1, col + 1).into_bytes()
            }
            (None, None, 'n', [[5]]) => b"\x1b[0n".to_vec(),
            _ => return,
        };
        let _ = self.0.send(reply);
    }
}

pub(crate) struct Snapshot {
    pub cells: Vec<(u16, u16, vt100::Cell)>,
    pub cursor: Option<(u16, u16)>,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    pub status: Status,
}

pub(crate) struct Session {
    state: Arc<Mutex<State>>,
    input: Sender<Vec<u8>>,
    resize: Option<Sender<PtySize>>,
    size: PtySize,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    #[allow(dead_code)]
    pub fn start(cwd: &Path, size: PtySize, ctx: egui::Context) -> Self {
        Self::start_for(cwd, size, ctx, Language::PtBr)
    }

    pub fn start_for(cwd: &Path, size: PtySize, ctx: egui::Context, lang: Language) -> Self {
        let executable = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
            .unwrap_or_else(|| PathBuf::from("powershell.exe"));
        let mut command = CommandBuilder::new(executable);
        command.arg("-NoLogo");
        Self::spawn(cwd.to_owned(), command, size, ctx, lang)
    }

    pub fn start_command(
        cwd: &Path,
        program: &Path,
        args: &[String],
        envs: &[(std::ffi::OsString, Option<std::ffi::OsString>)],
        size: PtySize,
        ctx: egui::Context,
        lang: Language,
    ) -> Self {
        let program = program.to_owned();
        let args = args.to_owned();
        let envs = envs.to_owned();
        let build = move || {
            let mut command = CommandBuilder::new(program);
            command.args(args);
            for (key, value) in envs {
                if let Some(value) = value {
                    command.env(key, value);
                } else {
                    command.env_remove(key);
                }
            }
            command
        };
        Self::launch(cwd.to_path_buf(), build, size, ctx, lang, false)
    }

    fn spawn(
        cwd: PathBuf,
        command: CommandBuilder,
        size: PtySize,
        ctx: egui::Context,
        lang: Language,
    ) -> Self {
        Self::launch(cwd, move || command, size, ctx, lang, true)
    }
    fn launch(
        cwd: PathBuf,
        build: impl FnOnce() -> CommandBuilder + Send + 'static,
        size: PtySize,
        ctx: egui::Context,
        lang: Language,
        managed: bool,
    ) -> Self {
        let (input, input_rx) = unbounded();
        let state = Arc::new(Mutex::new(State {
            parser: vt100::Parser::new_with_callbacks(
                NonZeroU16::new(size.rows).unwrap(),
                NonZeroU16::new(size.cols).unwrap(),
                SCROLLBACK,
                Replies(input.clone()),
            ),
            status: Status::Starting,
        }));
        let (resize, resize_rx) = unbounded();
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let mut command = build();
            command.cwd(&cwd);
            let status = match run(
                &cwd, command, size, &shared, &ctx, input_rx, resize_rx, lang, managed,
            ) {
                Ok(code) => Status::Exited(code),
                Err(err) => Status::Failed(format!("{err:#}")),
            };
            shared.lock().unwrap().status = status;
            ctx.request_repaint();
        });
        Self {
            state,
            input,
            resize: Some(resize),
            size,
            worker: Some(worker),
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn test_shell(cwd: PathBuf, script: &str, ctx: egui::Context) -> Self {
        let mut command = CommandBuilder::new("powershell.exe");
        command.args(["-NoLogo", "-NoProfile", "-Command", script]);
        Self::spawn(cwd, command, PtySize::default(), ctx, Language::PtBr)
    }

    #[cfg(all(test, windows))]
    pub(crate) fn test_contains(&self, text: &str) -> bool {
        self.state
            .lock()
            .unwrap()
            .parser
            .screen()
            .contents()
            .contains(text)
    }

    pub fn resize(&mut self, size: PtySize) {
        if self.size != size {
            self.size = size;
            if let Some(resize) = &self.resize {
                let _ = resize.send(size);
            }
        }
    }

    pub fn send(&self, bytes: Vec<u8>) {
        self.state
            .lock()
            .unwrap()
            .parser
            .screen_mut()
            .set_scrollback(0);
        let _ = self.input.send(bytes);
    }

    pub fn stop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            if state.status.is_open() {
                state.status = Status::Stopping;
            }
        }
        self.resize.take();
    }

    pub fn status(&self) -> Status {
        self.state.lock().unwrap().status.clone()
    }

    pub fn wait(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    /// Texto da tela visível entre duas células (fim inclusivo), para copiar a seleção.
    pub fn text_between(&self, start: (u16, u16), end: (u16, u16)) -> String {
        let state = self.state.lock().unwrap();
        state
            .parser
            .screen()
            .contents_between(start.0, start.1, end.0, end.1.saturating_add(1))
    }

    pub fn contents(&self) -> String {
        self.state.lock().unwrap().parser.screen().contents()
    }

    pub fn snapshot(&self, scroll: i32) -> Snapshot {
        let mut state = self.state.lock().unwrap();
        let status = state.status.clone();
        let screen = state.parser.screen_mut();
        if scroll != 0 {
            let offset = screen.scrollback().saturating_add_signed(scroll as isize);
            screen.set_scrollback(offset);
        }
        let (rows, cols) = screen.size();
        let mut cells = Vec::new();
        for row in 0..rows.get() {
            for col in 0..cols.get() {
                if let Some(cell) = screen.cell(row, col)
                    && (cell.has_contents()
                        || cell.bgcolor() != vt100::Color::Default
                        || cell.inverse()
                        || cell.underline())
                {
                    cells.push((row, col, cell.clone()));
                }
            }
        }
        Snapshot {
            cells,
            cursor: (screen.scrollback() == 0 && !screen.hide_cursor())
                .then(|| screen.cursor_position()),
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
            status,
        }
    }
}

/// Quem nasce num grupo de processos novo ignora Ctrl+C, e os filhos herdam isso.
/// Reativa o sinal para o PowerShell poder ser interrompido, seja qual for o lançador.
#[cfg(windows)]
fn restore_ctrl_c() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: *const std::ffi::c_void, add: i32) -> i32;
    }
    // SAFETY: handler nulo com `add = 0` só limpa o atributo "ignorar Ctrl+C" do processo.
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 0) };
}

#[allow(clippy::too_many_arguments)]
fn run(
    cwd: &Path,
    command: CommandBuilder,
    size: PtySize,
    state: &Arc<Mutex<State>>,
    ctx: &egui::Context,
    input: Receiver<Vec<u8>>,
    resize: Receiver<PtySize>,
    lang: Language,
    managed: bool,
) -> Result<u32> {
    if matches!(state.lock().unwrap().status, Status::Stopping) {
        return Ok(1);
    }
    ensure!(
        cwd.is_dir(),
        "{}: {}",
        lang.t(
            "A pasta do projeto não está disponível",
            "The project folder is not available",
        ),
        cwd.display()
    );
    let pty = native_pty_system().openpty(size).context(lang.t(
        "Não foi possível abrir a pseudoconsole",
        "Could not open the pseudoconsole",
    ))?;
    let mut reader = pty.master.try_clone_reader()?;
    let mut writer = pty.master.take_writer()?;
    #[cfg(windows)]
    restore_ctrl_c();
    if matches!(state.lock().unwrap().status, Status::Stopping) {
        return Ok(1);
    }
    let mut child = pty.slave.spawn_command(command).context(lang.t(
        "Não foi possível abrir o terminal",
        "Could not open the terminal",
    ))?;
    #[cfg(windows)]
    // O navegador iniciado pelo CLI não deve herdar o job global. Fechar a ConPTY
    // encerra os processos conectados ao terminal, inclusive os filhos do CLI.
    if managed && let Some(pid) = child.process_id() {
        crate::process_job::attach_pid(pid);
    }
    drop(pty.slave);

    let state_reader = state.clone();
    let ctx_reader = ctx.clone();
    let output_worker = thread::spawn(move || {
        let mut buffer = [0; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    state_reader.lock().unwrap().parser.process(&buffer[..n]);
                    ctx_reader.request_repaint();
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let (stop_writer, stop) = bounded::<()>(0);
    let input_worker = thread::spawn(move || {
        loop {
            select_biased! {
                recv(stop) -> _ => break,
                recv(input) -> message => {
                    let Ok(bytes) = message else { break };
                    if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    {
        let mut state = state.lock().unwrap();
        if matches!(state.status, Status::Starting) {
            state.status = Status::Running;
        }
    }
    ctx.request_repaint();

    let result = (|| -> Result<u32> {
        loop {
            if let Some(exit) = child.try_wait()? {
                return Ok(exit.exit_code());
            }
            match resize.recv_timeout(Duration::from_millis(100)) {
                Ok(size) => {
                    let size = resize.try_iter().last().unwrap_or(size);
                    // Atualiza a grade antes de receber o redesenho disparado pelo ConPTY.
                    state.lock().unwrap().parser.set_size(
                        NonZeroU16::new(size.rows).unwrap(),
                        NonZeroU16::new(size.cols).unwrap(),
                    );
                    pty.master.resize(size).context(lang.t(
                        "Não foi possível redimensionar o terminal",
                        "Could not resize the terminal",
                    ))?;
                    ctx.request_repaint();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(1),
            }
        }
    })();

    // O leitor drena a saída final e o escritor ainda pode responder à consulta do cursor.
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    drop(pty.master);
    drop(stop_writer);
    let _ = output_worker.join();
    let _ = input_worker.join();
    let _ = child.wait();
    result
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_until(
        session: &Session,
        step: &str,
        condition: impl Fn(&vt100::Screen, &Status) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            {
                let state = session.state.lock().unwrap();
                if condition(state.parser.screen(), &state.status) {
                    return;
                }
                if let Status::Failed(error) = &state.status {
                    panic!("{error}");
                }
                if Instant::now() >= deadline {
                    let contents = state.parser.screen().contents();
                    drop(state);
                    panic!("PowerShell em {step}: {contents}");
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn fake(script: &str) -> Session {
        Session::start_command(
            &std::env::temp_dir(),
            Path::new("powershell.exe"),
            &["-NoProfile".into(), "-Command".into(), script.into()],
            &[("PRUMO_TEST".into(), Some("TTY".into()))],
            PtySize::default(),
            egui::Context::default(),
            Language::PtBr,
        )
    }

    #[test]
    fn comando_recebe_tty_e_preserva_codigo() {
        let session = fake("Write-Host ($env:PRUMO_TEST + [Console]::IsInputRedirected); exit 3");
        wait_until(&session, "TTY", |screen, status| {
            matches!(status, Status::Exited(3)) && screen.contents().contains("TTYFalse")
        });
    }

    #[test]
    fn stop_encerra_filho_da_pseudoconsole() {
        let mut session = fake(
            "$p=Start-Process ping.exe -NoNewWindow -ArgumentList '-n 60 127.0.0.1' -PassThru; Write-Host ('PID='+$p.Id+'!'); $p.WaitForExit()",
        );
        wait_until(&session, "filho", |screen, _| {
            screen.contents().contains('!')
        });
        let pid: u32 = session
            .state
            .lock()
            .unwrap()
            .parser
            .screen()
            .contents()
            .split("PID=")
            .nth(1)
            .unwrap()
            .split('!')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let alive = || {
            crate::process_job::ProcessSampler::default()
                .sample_pids(vec![pid])
                .child_count
                > 0
        };
        assert!(alive());
        session.stop();
        wait_until(&session, "encerramento", |_, status| {
            !status.is_open() && !alive()
        });
    }

    #[test]
    fn powershell_recebe_texto_e_redimensiona_no_projeto() {
        let cwd = std::env::temp_dir();
        let expected_cwd = std::fs::canonicalize(&cwd).unwrap();
        let mut command = CommandBuilder::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "Write-Host ('DIR=' + (Get-Location).Path); \
             $answer = Read-Host 'PRUMO_INPUT'; \
             $deadline = [DateTime]::UtcNow.AddSeconds(3); \
             while ([Console]::WindowWidth -eq 80 -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 20 }; \
             1..45 | ForEach-Object { Write-Host ('LINHA=' + $_) }; \
             Write-Host ('PRUMO_RESULT=' + $answer + ':' + [Console]::WindowWidth) -ForegroundColor Green",
        ]);
        let size = PtySize {
            rows: 15,
            cols: 80,
            ..Default::default()
        };
        let mut session = Session::spawn(
            cwd.clone(),
            command,
            size,
            egui::Context::default(),
            Language::PtBr,
        );
        wait_until(&session, "inicialização", |screen, _| {
            let text = screen.contents();
            let reported_cwd = text.lines().find_map(|line| line.strip_prefix("DIR="));
            // O Windows pode fornecer TEMP com um alias curto e o PowerShell mostrar o caminho longo.
            text.contains("PRUMO_INPUT")
                && reported_cwd
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .is_some_and(|path| path == expected_cwd)
        });
        session.resize(PtySize { cols: 100, ..size });
        wait_until(&session, "redimensionamento", |screen, _| {
            screen.size().1.get() == 100
        });
        session.send("ação\r".as_bytes().to_vec());
        wait_until(&session, "saída", |screen, status| {
            matches!(status, Status::Exited(_))
                && screen.contents().contains("PRUMO_RESULT=ação:100")
        });
        assert!(session.snapshot(0).cells.iter().any(|(_, _, cell)| {
            cell.contents() == "P" && matches!(cell.fgcolor(), vt100::Color::Idx(2 | 10))
        }));
        let oldest = session.snapshot(2_000);
        assert!(oldest.cursor.is_none());
        let first_screen: String = oldest
            .cells
            .into_iter()
            .map(|(_, _, cell)| cell.contents().to_owned())
            .collect();
        assert!(first_screen.contains("LINHA=1"));
        session.wait();
    }

    #[test]
    fn ctrl_c_interrompe_o_powershell() {
        let mut command = CommandBuilder::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "Write-Host 'PRUMO_READY'; Start-Sleep -Seconds 30; Write-Host 'PRUMO_FINISHED'",
        ]);
        let mut session = Session::spawn(
            std::env::temp_dir(),
            command,
            PtySize::default(),
            egui::Context::default(),
            Language::PtBr,
        );
        wait_until(&session, "início do comando", |screen, _| {
            screen.contents().contains("PRUMO_READY")
        });
        session.send(vec![3]);
        wait_until(&session, "interrupção", |screen, status| {
            matches!(status, Status::Exited(_)) && !screen.contents().contains("PRUMO_FINISHED")
        });
        session.wait();
    }
}
