//! Relógio do núcleo. Em produção mede o tempo desde o início da execução; nos testes é
//! avançado à mão, para prazos sem esperas reais.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

/// Instante em milissegundos desde o início da execução.
#[derive(
    serde::Serialize,
    serde::Deserialize,
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
)]
pub struct Tick(pub u64);

impl Tick {
    pub fn plus_ms(self, ms: u64) -> Self {
        Self(self.0.saturating_add(ms))
    }
}

pub trait Clock {
    fn now(&self) -> Tick;
}

/// Relógio monotônico real.
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Tick {
        Tick(self.start.elapsed().as_millis() as u64)
    }
}

/// Relógio controlado pelos testes. Os clones compartilham o mesmo instante.
#[derive(Clone, Default)]
pub struct ManualClock {
    now: Rc<Cell<u64>>,
}

impl ManualClock {
    pub fn advance(&self, ms: u64) {
        self.now.set(self.now.get().saturating_add(ms));
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Tick {
        Tick(self.now.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relogio_manual_compartilha_o_instante_entre_clones() {
        let a = ManualClock::default();
        let b = a.clone();
        a.advance(1500);
        assert_eq!(b.now(), Tick(1500));
        assert_eq!(b.now().plus_ms(500), Tick(2000));
    }

    #[test]
    fn relogio_do_sistema_nao_volta() {
        let c = SystemClock::new();
        let t0 = c.now();
        assert!(c.now() >= t0);
    }
}
