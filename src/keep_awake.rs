//! Impede o Windows de suspender enquanto há algum agente executando um turno, com período de
//! carência após o término para não oscilar entre mensagens da fila.

use std::time::{Duration, Instant};

#[cfg(all(windows, not(test)))]
const ES_CONTINUOUS: u32 = 0x8000_0000;
#[cfg(all(windows, not(test)))]
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

#[cfg(all(windows, not(test)))]
unsafe extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

const GRACE_PERIOD: Duration = Duration::from_secs(60);

pub struct KeepAwake {
    active: bool,
    last_busy: Option<Instant>,
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwake {
    pub fn new() -> Self {
        Self {
            active: false,
            last_busy: None,
        }
    }

    /// Atualiza o estado conforme haja turnos ativos.
    pub fn update(&mut self, busy: bool) {
        self.update_at(busy, Instant::now());
    }

    fn update_at(&mut self, busy: bool, now: Instant) {
        if busy {
            self.last_busy = Some(now);
            if !self.active {
                self.active = true;
                set_awake(true);
            }
        } else if self.active
            && self
                .last_busy
                .is_none_or(|t| now.saturating_duration_since(t) >= GRACE_PERIOD)
        {
            self.active = false;
            set_awake(false);
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            set_awake(false);
        }
    }
}

#[cfg(all(windows, not(test)))]
fn set_awake(on: bool) {
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: chamada pura à API Win32 `SetThreadExecutionState` com flags válidos.
    unsafe {
        SetThreadExecutionState(flags);
    }
}

#[cfg(any(not(windows), test))]
fn set_awake(_on: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ativa_em_turno_e_respeita_carencia() {
        let mut ka = KeepAwake::new();
        let t0 = Instant::now();
        ka.update_at(false, t0);
        assert!(!ka.active);

        ka.update_at(true, t0);
        assert!(ka.active);

        // 30 s depois de parar ainda está na carência.
        ka.update_at(false, t0 + Duration::from_secs(30));
        assert!(ka.active);

        // Passados 60 s, libera.
        ka.update_at(false, t0 + Duration::from_secs(60));
        assert!(!ka.active);
    }
}
