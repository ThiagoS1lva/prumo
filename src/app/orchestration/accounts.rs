//! Contas dos agentes lidas fora da thread da interface. `claude auth status` e o
//! `codex app-server` levam segundos; a fábrica de sessões só consulta este cache e nunca espera.
//! Os outros providers não sobem processo para identificar a conta e ficam de fora.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::model::Provider;
use crate::orchestration::driver::AccountStatus;

/// Depois disso a conta é lida de novo (login trocado fora do Prumo).
const FRESH: Duration = Duration::from_secs(10 * 60);

type Lookup = Arc<dyn Fn(Provider, &Path) -> Result<String, String> + Send + Sync>;

#[derive(Default)]
struct Slot {
    value: Option<Result<String, String>>,
    read_at: Option<Instant>,
    pending: bool,
}

#[derive(Clone)]
pub(crate) struct AccountCache {
    slots: Arc<Mutex<HashMap<Provider, Slot>>>,
    lookup: Lookup,
}

impl Default for AccountCache {
    fn default() -> Self {
        // Testes de interface desenham o painel: não sobem `claude`/`codex` de verdade.
        if cfg!(test) {
            return Self::with_lookup(Arc::new(|_, _| Err("sem consulta em teste".into())));
        }
        Self::with_lookup(Arc::new(real_lookup))
    }
}

fn real_lookup(provider: Provider, cwd: &Path) -> Result<String, String> {
    let email = match provider {
        Provider::Claude => {
            crate::sources::account::claude_status(cwd)
                .map_err(|e| e.to_string())?
                .email
        }
        Provider::Codex => {
            crate::sources::account::codex_status(None, cwd)
                .map_err(|e| e.to_string())?
                .email
        }
        _ => return Err("sem consulta de conta".into()),
    };
    email.ok_or_else(|| format!("conta indisponível para {}", provider.label()))
}

/// Só estes sobem um processo para dizer a conta.
fn is_slow(provider: Provider) -> bool {
    matches!(provider, Provider::Claude | Provider::Codex)
}

impl AccountCache {
    fn with_lookup(lookup: Lookup) -> Self {
        Self {
            slots: Arc::default(),
            lookup,
        }
    }

    /// Pede a leitura em segundo plano se a conta não é conhecida ou ficou velha.
    pub fn request(&self, provider: Provider, cwd: &Path, ctx: &egui::Context) {
        if !is_slow(provider) {
            return;
        }
        {
            let mut slots = self.slots.lock().unwrap();
            let slot = slots.entry(provider).or_default();
            if slot.pending || slot.read_at.is_some_and(|at| at.elapsed() < FRESH) {
                return;
            }
            slot.pending = true;
        }
        let slots = Arc::clone(&self.slots);
        let lookup = Arc::clone(&self.lookup);
        let cwd: PathBuf = cwd.to_path_buf();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("orquestracao-conta".into())
            .spawn(move || {
                let value = lookup(provider, &cwd);
                let mut slots = slots.lock().unwrap();
                let slot = slots.entry(provider).or_default();
                slot.value = Some(value);
                slot.read_at = Some(Instant::now());
                slot.pending = false;
                ctx.request_repaint();
            });
        if spawned.is_err() {
            let mut slots = self.slots.lock().unwrap();
            let slot = slots.entry(provider).or_default();
            slot.pending = false;
        }
    }

    pub fn request_all(
        &self,
        providers: impl IntoIterator<Item = Provider>,
        cwd: &Path,
        ctx: &egui::Context,
    ) {
        for provider in providers {
            self.request(provider, cwd, ctx);
        }
    }

    /// Todas as contas lentas destes providers já foram lidas (com ou sem sucesso).
    pub fn ready(&self, providers: impl IntoIterator<Item = Provider>) -> bool {
        let slots = self.slots.lock().unwrap();
        providers
            .into_iter()
            .filter(|p| is_slow(*p))
            .all(|p| slots.get(&p).is_some_and(|s| s.value.is_some()))
    }

    /// Estado sem esperar: `Pending` enquanto a primeira leitura não terminou.
    pub fn status(&self, provider: Provider) -> AccountStatus {
        let slots = self.slots.lock().unwrap();
        match slots.get(&provider).and_then(|s| s.value.clone()) {
            Some(Ok(account)) => AccountStatus::Known(account),
            Some(Err(reason)) => AccountStatus::Unavailable(reason),
            None => AccountStatus::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn wait_ready(cache: &AccountCache, providers: &[Provider]) {
        let until = Instant::now() + Duration::from_secs(5);
        while !cache.ready(providers.iter().copied()) {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn le_a_conta_em_segundo_plano_uma_vez_e_responde_sem_esperar() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let (gate_tx, gate_rx) = crossbeam_channel::unbounded::<()>();
        let cache = AccountCache::with_lookup(Arc::new(move |provider, _| {
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = gate_rx.recv();
            match provider {
                Provider::Claude => Ok("conta@exemplo.local".into()),
                _ => Err("sem login".into()),
            }
        }));
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir();
        let all = [Provider::Claude, Provider::Codex, Provider::Opencode];
        cache.request_all(all, &dir, &ctx);
        cache.request_all(all, &dir, &ctx);
        // A consulta está presa no processo: o estado sai na hora, como pendente.
        assert_eq!(cache.status(Provider::Claude), AccountStatus::Pending);
        assert!(!cache.ready(all));
        // OpenCode não sobe processo: não entra no cache nem atrasa o "pronto".
        assert!(cache.ready([Provider::Opencode]));
        gate_tx.send(()).unwrap();
        gate_tx.send(()).unwrap();
        wait_ready(&cache, &all);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "uma leitura por provider");
        assert_eq!(
            cache.status(Provider::Claude),
            AccountStatus::Known("conta@exemplo.local".into())
        );
        assert!(matches!(
            cache.status(Provider::Codex),
            AccountStatus::Unavailable(_)
        ));
        cache.request(Provider::Claude, &dir, &ctx);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "conta recente não é relida"
        );
    }
}
