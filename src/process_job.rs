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

use std::collections::HashMap;
use std::process::Child;
use std::time::Instant;

/// Informações de um processo pertencente ao Prumo (o próprio app ou um filho no Job Object).
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub memory_bytes: u64,
    /// Uso de CPU estimado em percentual normalizado pelo número de CPUs lógicas (0..100).
    pub cpu_percent: f32,
    pub is_self: bool,
}

/// Fotografia consolidada do Prumo e dos processos filhos ativos no Job Object.
#[derive(Clone, Debug, Default)]
pub struct ProcessSnapshot {
    pub processes: Vec<ProcessInfo>,
    pub total_memory_bytes: u64,
    pub total_cpu_percent: f32,
    /// Quantidade de processos filhos (excluindo o próprio `prumo.exe`).
    pub child_count: usize,
}

impl ProcessSnapshot {
    /// Quantidade de `node.exe` vivos. Cada MCP por `npx` abre dois (o `npx-cli.js` e o
    /// servidor); com `node <entrypoint>` direto sobra um. É a medida do ganho de trocar um
    /// pelo outro. O nome vem do caminho da imagem, sem ler linha de comando (que pode trazer
    /// chaves de API dos MCPs).
    pub fn node_count(&self) -> usize {
        self.processes
            .iter()
            .filter(|p| {
                p.name.eq_ignore_ascii_case("node.exe") || p.name.eq_ignore_ascii_case("node")
            })
            .count()
    }
}

/// Amostrador com estado mínimo para calcular delta de CPU entre leituras.
#[derive(Default)]
pub struct ProcessSampler {
    prev_cpu_ticks: HashMap<u32, u64>,
    prev_at: Option<Instant>,
}

impl ProcessSampler {
    /// Lê o estado atual do próprio processo e de todos os processos vivos no Job Object global.
    pub fn sample(&mut self) -> ProcessSnapshot {
        #[cfg(windows)]
        {
            self.sample_pids(imp::global_pids())
        }
        #[cfg(not(windows))]
        {
            let _ = (&mut self.prev_cpu_ticks, &mut self.prev_at);
            ProcessSnapshot::default()
        }
    }

    #[cfg(windows)]
    pub(crate) fn sample_pids(&mut self, child_pids: Vec<u32>) -> ProcessSnapshot {
        let now = Instant::now();
        let elapsed_ticks = self
            .prev_at
            .map(|prev| now.saturating_duration_since(prev).as_nanos() as u64 / 100)
            .unwrap_or(0);
        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get() as f64)
            .unwrap_or(1.0)
            .max(1.0);

        let self_pid = std::process::id();
        let mut ordered_pids = Vec::with_capacity(1 + child_pids.len());
        ordered_pids.push((self_pid, true));
        for pid in child_pids {
            if pid != self_pid {
                ordered_pids.push((pid, false));
            }
        }

        let mut next_ticks = HashMap::with_capacity(ordered_pids.len());
        let mut processes = Vec::with_capacity(ordered_pids.len());
        let mut total_memory_bytes = 0u64;
        let mut total_cpu_percent = 0.0f32;
        let mut child_count = 0usize;

        for (pid, is_self) in ordered_pids {
            let Some(raw) = imp::query_process(pid) else {
                continue;
            };
            let cpu_percent = if elapsed_ticks > 0 {
                if let Some(&prev) = self.prev_cpu_ticks.get(&pid) {
                    let delta = raw.cpu_ticks.saturating_sub(prev) as f64;
                    ((delta / (elapsed_ticks as f64 * cpu_count)) * 100.0).clamp(0.0, 100.0) as f32
                } else {
                    0.0
                }
            } else {
                0.0
            };
            next_ticks.insert(pid, raw.cpu_ticks);
            total_memory_bytes = total_memory_bytes.saturating_add(raw.memory_bytes);
            total_cpu_percent += cpu_percent;
            if !is_self {
                child_count += 1;
            }
            processes.push(ProcessInfo {
                pid,
                name: raw.name,
                memory_bytes: raw.memory_bytes,
                cpu_percent,
                is_self,
            });
        }

        // Mantém o próprio Prumo no topo e ordena os filhos por memória decrescente.
        processes.sort_by(|a, b| {
            b.is_self
                .cmp(&a.is_self)
                .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
                .then_with(|| a.pid.cmp(&b.pid))
        });

        self.prev_cpu_ticks = next_ticks;
        self.prev_at = Some(now);

        ProcessSnapshot {
            processes,
            total_memory_bytes,
            total_cpu_percent: total_cpu_percent.clamp(0.0, 100.0),
            child_count,
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    pub type Handle = *mut c_void;

    const JOB_OBJECT_BASIC_PROCESS_ID_LIST: u32 = 3;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    /// Direitos mínimos exigidos por `AssignProcessToJobObject`.
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const ERROR_MORE_DATA: u32 = 234;

    pub struct RawProcessMetrics {
        pub name: String,
        pub memory_bytes: u64,
        pub cpu_ticks: u64,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low_date_time: u32,
        high_date_time: u32,
    }

    impl FileTime {
        fn to_u64(self) -> u64 {
            ((self.high_date_time as u64) << 32) | (self.low_date_time as u64)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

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
        fn QueryInformationJobObject(
            job: Handle,
            info_class: u32,
            info: *mut c_void,
            info_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn K32GetProcessMemoryInfo(
            process: Handle,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
        fn GetProcessTimes(
            process: Handle,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn GetLastError() -> u32;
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

        /// Devolve os PIDs vivos atribuídos a este Job Object.
        pub fn list_pids(&self) -> Vec<u32> {
            let mut capacity = 64usize;
            for _ in 0..8 {
                // Header: 2x u32 (8 bytes) seguido de `capacity` elementos `usize`.
                let mut words = vec![0usize; 1 + capacity];
                let byte_len = (words.len() * std::mem::size_of::<usize>()) as u32;
                let mut returned = 0u32;
                // SAFETY: `self.handle` é um Job Object válido e `words` está alinhado a `usize`.
                let ok = unsafe {
                    QueryInformationJobObject(
                        self.handle,
                        JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                        words.as_mut_ptr().cast(),
                        byte_len,
                        &raw mut returned,
                    )
                };
                if ok == 0 {
                    // SAFETY: leitura do código de erro da thread atual.
                    if unsafe { GetLastError() } == ERROR_MORE_DATA {
                        capacity *= 2;
                        continue;
                    }
                    return Vec::new();
                }
                let header = words[0].to_ne_bytes();
                let assigned = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]);
                let in_list = u32::from_ne_bytes([header[4], header[5], header[6], header[7]]);
                if assigned > in_list && (assigned as usize) > capacity {
                    capacity = (assigned as usize).next_power_of_two();
                    continue;
                }
                let count = (in_list as usize).min(capacity);
                return words[1..1 + count]
                    .iter()
                    .filter_map(|&raw| u32::try_from(raw).ok().filter(|&pid| pid != 0))
                    .collect();
            }
            Vec::new()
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

    pub fn global_pids() -> Vec<u32> {
        global().map_or_else(Vec::new, JobObject::list_pids)
    }

    pub fn query_process(pid: u32) -> Option<RawProcessMetrics> {
        // SAFETY: chamada Win32 pura; o handle é fechado antes do retorno.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }

        let mut name_buf = [0u16; 512];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: `handle` é válido e `name_buf` tem tamanho `name_len`.
        let name = if unsafe {
            QueryFullProcessImageNameW(handle, 0, name_buf.as_mut_ptr(), &raw mut name_len) != 0
        } {
            let full = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            full.rsplit(['\\', '/'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&full)
                .to_string()
        } else {
            format!("pid {pid}")
        };

        let mut counters = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            ..Default::default()
        };
        // SAFETY: `handle` é válido e `counters.cb` corresponde ao tamanho da struct.
        let memory_bytes =
            if unsafe { K32GetProcessMemoryInfo(handle, &raw mut counters, counters.cb) != 0 } {
                counters.working_set_size as u64
            } else {
                0
            };

        let (mut creation, mut exit, mut kernel, mut user) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        // SAFETY: `handle` é válido e todos os ponteiros apontam para variáveis locais.
        let cpu_ticks = if unsafe {
            GetProcessTimes(
                handle,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            ) != 0
        } {
            kernel.to_u64().saturating_add(user.to_u64())
        } else {
            0
        };

        // SAFETY: `handle` foi aberto acima e fechado uma única vez.
        unsafe { CloseHandle(handle) };

        Some(RawProcessMetrics {
            name,
            memory_bytes,
            cpu_ticks,
        })
    }

    pub fn terminate_child(pid: u32) -> bool {
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        // Só encerra se o PID ainda pertencer ao Job Object do Prumo.
        if !global_pids().contains(&pid) {
            return false;
        }
        // SAFETY: chamada Win32 pura; o handle é fechado logo abaixo.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return false;
        }
        // SAFETY: `handle` foi aberto com `PROCESS_TERMINATE`.
        let ok = unsafe { TerminateProcess(handle, 1) != 0 };
        // SAFETY: `handle` é fechado uma única vez.
        unsafe { CloseHandle(handle) };
        ok
    }

    pub fn terminate_all_children() -> usize {
        let mut count = 0;
        for pid in global_pids() {
            if terminate_child(pid) {
                count += 1;
            }
        }
        count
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

/// Encerra um processo filho pertencente ao Job Object global do Prumo.
pub fn terminate_child(pid: u32) -> bool {
    #[cfg(windows)]
    {
        imp::terminate_child(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

/// Encerra todos os processos filhos ativos no Job Object global do Prumo.
pub fn terminate_all_children() -> usize {
    #[cfg(windows)]
    {
        imp::terminate_all_children()
    }
    #[cfg(not(windows))]
    {
        0
    }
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

    #[test]
    fn lista_e_amostra_processos_no_job() {
        let job = JobObject::new().expect("Job Object criado");
        let mut child = Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("cmd iniciado");
        assert!(job.assign_child(&child), "filho atribuído ao Job Object");

        std::thread::sleep(Duration::from_millis(200));
        let pids = job.list_pids();
        assert!(
            pids.contains(&child.id()),
            "list_pids deve incluir o PID do filho"
        );

        let mut sampler = super::ProcessSampler::default();
        let snap = sampler.sample_pids(pids);
        assert!(snap.child_count >= 1);
        assert!(snap.processes.first().is_some_and(|p| p.is_self));
        let found = snap.processes.iter().find(|p| p.pid == child.id());
        assert!(found.is_some(), "snapshot deve incluir o filho");
        assert!(found.unwrap().memory_bytes > 0);
        assert!(snap.total_memory_bytes >= found.unwrap().memory_bytes);

        drop(job);
        let _ = child.wait();
    }

    #[test]
    fn nao_encerra_o_proprio_processo() {
        assert!(!super::terminate_child(std::process::id()));
        assert!(!super::terminate_child(0));
    }
}
