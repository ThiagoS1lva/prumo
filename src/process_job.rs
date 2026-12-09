//! Win32 Job Object compartilhado pelos processos filhos gerenciados pelo Prumo.
//!
//! Todos os agentes (`claude`, `agy`, `codex`), sondagens, testes de MCP e o terminal embutido
//! entram neste Job Object com `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Se o Prumo fechar, travar
//! ou for encerrado pelo Gerenciador de Tarefas, o kernel do Windows encerra automaticamente
//! toda a árvore de descendentes sem deixar processos órfãos.
//!
//! O próprio processo do Prumo **não** entra neste Job Object de propósito: processos externos
//! que precisam sobreviver ao Prumo (como o `Update.exe` do Velopack, o Explorer ou o navegador
//! aberto em links/login) não são afetados.

use std::process::Child;

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    pub type Handle = *mut c_void;

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    /// Direitos mínimos exigidos por `AssignProcessToJobObject`.
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SET_QUOTA: u32 = 0x0100;

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            info_class: u32,
            info: *const c_void,
            info_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
    }

    /// Um Job Object do Windows configurado com `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub struct JobObject {
        handle: Handle,
    }

    // SAFETY: handles de Job Object do Windows podem ser usados de qualquer thread.
    unsafe impl Send for JobObject {}
    unsafe impl Sync for JobObject {}

    impl JobObject {
        pub fn new() -> Option<Self> {
            // SAFETY: atributos e nome nulos criam um job anônimo não herdável.
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                return None;
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `handle` é válido e `info` tem o layout exato esperado pela API Win32.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    (&raw const info).cast(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                )
            };
            if ok == 0 {
                // SAFETY: `handle` foi criado acima e não é mais usado após o fechamento.
                unsafe { CloseHandle(handle) };
                return None;
            }
            Some(Self { handle })
        }

        pub fn assign_child(&self, child: &Child) -> bool {
            self.assign_handle(child.as_raw_handle())
        }

        pub fn assign_handle(&self, process: Handle) -> bool {
            if process.is_null() {
                return false;
            }
            // SAFETY: `self.handle` é um Job Object válido; `process` é um handle de processo.
            unsafe { AssignProcessToJobObject(self.handle, process) != 0 }
        }

        pub fn assign_pid(&self, pid: u32) -> bool {
            // SAFETY: chamada Win32 pura; o handle devolvido é fechado logo abaixo.
            let process = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SET_QUOTA, 0, pid) };
            if process.is_null() {
                return false;
            }
            let assigned = self.assign_handle(process);
            // SAFETY: `process` foi aberto acima e fechado uma única vez.
            unsafe { CloseHandle(process) };
            assigned
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: `self.handle` é exclusivo desta instância e fechado uma única vez.
                unsafe { CloseHandle(self.handle) };
                self.handle = null_mut();
            }
        }
    }

    fn global() -> Option<&'static JobObject> {
        static JOB: OnceLock<Option<JobObject>> = OnceLock::new();
        JOB.get_or_init(JobObject::new).as_ref()
    }

    pub fn attach(child: &Child) -> bool {
        global().is_some_and(|job| job.assign_child(child))
    }

    pub fn attach_handle(process: Handle) -> bool {
        global().is_some_and(|job| job.assign_handle(process))
    }

    pub fn attach_pid(pid: u32) -> bool {
        global().is_some_and(|job| job.assign_pid(pid))
    }
}

/// Associa um processo filho ao Job Object global do Prumo.
pub fn attach(child: &Child) -> bool {
    #[cfg(windows)]
    {
        imp::attach(child)
    }
    #[cfg(not(windows))]
    {
        let _ = child;
        false
    }
}

/// Associa um processo já criado pelo handle Win32 (`CreateProcessW`) ao Job Object global.
#[cfg(windows)]
pub fn attach_handle(process: *mut std::ffi::c_void) -> bool {
    imp::attach_handle(process)
}

/// Associa um processo pelo PID (usado quando o handle não está exposto, como no `portable-pty`).
#[cfg(windows)]
pub fn attach_pid(pid: u32) -> bool {
    imp::attach_pid(pid)
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::JobObject;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[test]
    fn fechar_o_job_encerra_filho_e_neto() {
        let job = JobObject::new().expect("Job Object criado");
        let mut child = Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("cmd iniciado");
        assert!(job.assign_child(&child), "filho atribuído ao Job Object");

        // Dá tempo do `ping` neto subir e abrir a ponta de escrita do stdout.
        std::thread::sleep(Duration::from_millis(300));
        assert!(matches!(child.try_wait(), Ok(None)), "cmd ainda rodando");

        // Fechar o Job Object deve encerrar o `cmd` e o `ping` neto imediatamente.
        drop(job);

        let started = Instant::now();
        let deadline = started + Duration::from_secs(5);
        loop {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "filho não encerrou ao fechar o job"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // Se o `ping` neto tivesse sobrevivido, ele continuaria segurando o pipe de stdout aberto.
        let mut stdout = child.stdout.take().expect("stdout piped");
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stdout, &mut buf);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("pipe fechou porque o neto também foi encerrado");
    }

    #[test]
    fn atribuir_por_pid_tambem_encerra_ao_fechar_o_job() {
        let job = JobObject::new().expect("Job Object criado");
        let mut child = Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("cmd iniciado");
        assert!(job.assign_pid(child.id()), "processo atribuído por PID");

        drop(job);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "processo não encerrou ao fechar o job"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
