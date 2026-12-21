//! Testes dos grupos por worktree na sidebar, pelo que aparece na tela.

use std::path::PathBuf;

use eframe::App as _;
use eframe::egui;

use super::worktrees::groups::{Head, Place};
use super::{Config, PrumoApp, Workers};
use crate::model::{Provider, Thread};

/// Não existe no disco: o inventário do Git falha e não remonta os projetos no meio do teste.
const PROJETO: &str = r"C:\prumo-teste-inexistente\projeto";

struct Tela {
    ctx: egui::Context,
    app: PrumoApp,
    frame: eframe::Frame,
}

fn conversa(id: &str, ordem: i64) -> Thread {
    Thread {
        provider: Provider::Claude,
        account_id: None,
        id: id.into(),
        title: id.into(),
        cwd: PROJETO.into(),
        created_at: None,
        last_activity: chrono::Utc::now() - chrono::Duration::minutes(ordem),
        model: None,
        cost_usd: None,
        work_dir: None,
    }
}

fn tarefa() -> Place {
    Place::Tree {
        path: r"C:\prumo-teste-inexistente\tarefa".into(),
        head: Head::Branch("tarefa/exemplo".into()),
    }
}

impl Tela {
    /// Conversas em ordem de atividade, cada uma com o seu grupo (`None` = pasta principal).
    fn nova(conversas: &[(&str, Option<Place>)]) -> Self {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut config = Config::default();
        assert!(config.add_project(&PathBuf::from(PROJETO)));
        let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
        app.threads_loaded = true;
        for (ordem, (id, _)) in (0..).zip(conversas) {
            app.threads.push(conversa(id, ordem));
        }
        app.regroup();
        for (thread, (_, place)) in app.threads.iter().zip(conversas) {
            if let Some(place) = place {
                app.worktrees.places.insert(thread.key(), place.clone());
            }
        }
        let frame = eframe::Frame::_new_kittest();
        Self { ctx, app, frame }
    }

    /// Desenha um quadro e devolve os textos da área da sidebar, de cima para baixo.
    fn quadro(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let Self { ctx, app, frame } = self;
        let mut out = ctx.run_ui(input, |ui| app.ui(ui, frame));
        out.textures_delta.clear();
        let mut textos = Vec::new();
        for clipped in &out.shapes {
            coletar(&clipped.shape, clipped.clip_rect, &mut textos);
        }
        textos.retain(|(_, pos)| pos.x < 380.0);
        textos.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        textos
    }

    /// Só os textos que interessam ao teste, na ordem da tela.
    fn visiveis(&mut self, nomes: &[&str]) -> Vec<String> {
        self.quadro(vec![]);
        self.quadro(vec![])
            .into_iter()
            .map(|(texto, _)| texto)
            .filter(|texto| nomes.contains(&texto.as_str()))
            .collect()
    }

    fn clicar(&mut self, texto: &str, modifiers: egui::Modifiers) {
        let pos = self
            .quadro(vec![])
            .into_iter()
            .find(|(t, _)| t == texto)
            .unwrap_or_else(|| panic!("{texto} não está na tela"))
            .1;
        self.quadro(vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::PointerMoved(pos),
        ]);
        for pressed in [true, false] {
            self.quadro(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            }]);
        }
        self.quadro(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    }
}

fn coletar(shape: &egui::Shape, clip: egui::Rect, textos: &mut Vec<(String, egui::Pos2)>) {
    match shape {
        egui::Shape::Text(t) => {
            let centro = t.pos + t.galley.size() / 2.0;
            if clip.contains(centro) {
                textos.push((t.galley.text().to_string(), centro));
            }
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| coletar(s, clip, textos)),
        _ => {}
    }
}

const PRINCIPAL: &str = "Pasta principal";
const REMOVIDAS: &str = "Worktrees removidas";
const NOMES: [&str; 6] = [
    PRINCIPAL,
    "tarefa/exemplo",
    REMOVIDAS,
    "raiz",
    "work",
    "antiga",
];

fn tres_grupos() -> Tela {
    Tela::nova(&[
        ("antiga", Some(Place::Removed)),
        ("work", Some(tarefa())),
        ("raiz", None),
    ])
}

#[test]
fn sem_worktree_a_lista_fica_sem_cabecalhos() {
    let mut tela = Tela::nova(&[("raiz", None), ("work", None)]);
    assert_eq!(tela.visiveis(&NOMES), ["raiz", "work"]);
}

#[test]
fn grupos_aparecem_em_ordem_e_o_clique_abre_e_recolhe() {
    let mut tela = tres_grupos();
    let inicial = [PRINCIPAL, "raiz", "tarefa/exemplo", "work", REMOVIDAS];
    assert_eq!(tela.visiveis(&NOMES), inicial);

    tela.clicar(REMOVIDAS, egui::Modifiers::NONE);
    tela.clicar("tarefa/exemplo", egui::Modifiers::NONE);
    assert_eq!(
        tela.visiveis(&NOMES),
        [PRINCIPAL, "raiz", "tarefa/exemplo", REMOVIDAS, "antiga"]
    );
    tela.clicar(REMOVIDAS, egui::Modifiers::NONE);
    tela.clicar("tarefa/exemplo", egui::Modifiers::NONE);
    assert_eq!(tela.visiveis(&NOMES), inicial);
}

#[test]
fn shift_clique_atravessa_os_grupos_na_ordem_da_tela() {
    let mut tela = tres_grupos();
    tela.clicar("raiz", egui::Modifiers::COMMAND);
    tela.clicar("work", egui::Modifiers::SHIFT);
    let mut marcadas: Vec<_> = tela.app.multi_selected.iter().cloned().collect();
    marcadas.sort();
    // A conversa do grupo fechado não entra na seleção.
    assert_eq!(marcadas, ["claude:raiz", "claude:work"]);
}

#[test]
fn busca_abre_todos_os_grupos() {
    let mut tela = tres_grupos();
    tela.app.search = "antiga".into();
    let vistos = tela.visiveis(&[PRINCIPAL, "tarefa/exemplo", REMOVIDAS, "raiz", "work"]);
    assert_eq!(vistos, [REMOVIDAS]);
    // O texto da busca também é "antiga": conta as duas ocorrências.
    assert_eq!(tela.visiveis(&["antiga"]).len(), 2);
}

#[test]
fn mostrar_mais_vale_por_grupo() {
    let nomes: Vec<String> = (0..12).map(|i| format!("w{i}")).collect();
    let mut conversas: Vec<_> = nomes.iter().map(|n| (n.as_str(), Some(tarefa()))).collect();
    conversas.push(("raiz", None));
    let mut tela = Tela::nova(&conversas);
    let alvo = ["raiz", "w9", "w10", "w11"];
    assert_eq!(tela.visiveis(&alvo), ["raiz", "w9"]);
    tela.clicar("Mostrar mais (2)", egui::Modifiers::NONE);
    assert_eq!(tela.visiveis(&alvo), ["raiz", "w9", "w10", "w11"]);
}

#[test]
fn popover_da_compacta_usa_os_mesmos_grupos() {
    let mut tela = tres_grupos();
    tela.app.config.sidebar_compact = true;
    tela.quadro(vec![]);
    let popup = egui::Id::unique(("compact_project_popup", 0usize));
    egui::Popup::open_id(&tela.ctx, popup);
    assert_eq!(
        tela.visiveis(&NOMES),
        [PRINCIPAL, "raiz", "tarefa/exemplo", "work", REMOVIDAS]
    );
}

impl Tela {
    fn git_da_tarefa(&mut self, status: crate::sources::git::GitStatus) {
        self.app.git.insert(
            r"C:\prumo-teste-inexistente\tarefa".into(),
            super::GitEntry {
                result: Ok(Some(status)),
                at: chrono::Utc::now(),
            },
        );
    }

    fn respondendo(&mut self, id: &str, running: bool) {
        self.app.ensure_chat(id);
        self.app.chats.get_mut(id).unwrap().running = running;
    }
}

#[test]
fn avisa_quando_dois_agentes_respondem_na_mesma_pasta() {
    const AVISO: &str = "2 agentes nesta pasta";
    let mut tela = Tela::nova(&[("a", Some(tarefa())), ("b", Some(tarefa())), ("raiz", None)]);
    tela.respondendo("a", true);
    tela.respondendo("raiz", true);
    assert!(tela.visiveis(&[AVISO]).is_empty(), "pastas diferentes");
    tela.respondendo("b", true);
    assert_eq!(tela.visiveis(&[AVISO]), [AVISO]);
    tela.respondendo("a", false);
    assert!(tela.visiveis(&[AVISO]).is_empty(), "um deles terminou");

    // Subagente agrupado sob o pai não conta.
    tela.respondendo("a", true);
    let root = crate::orchestration::links::root_key(Provider::Claude, "raiz");
    tela.app.orch.links.record_child(
        &root,
        crate::orchestration::links::ChildLink {
            provider: Provider::Claude,
            id: "a".into(),
            role: "Testes".into(),
            task_label: "t1".into(),
            run: String::new(),
        },
    );
    assert!(tela.visiveis(&[AVISO]).is_empty(), "subagente");
}

#[test]
fn cabecalho_mostra_a_contagem_de_alteracoes_da_worktree() {
    let mut tela = tres_grupos();
    tela.git_da_tarefa(crate::sources::git::GitStatus {
        unstaged: 2,
        untracked: 1,
        ..Default::default()
    });
    assert_eq!(tela.visiveis(&["3 alt."]), ["3 alt."]);
}

#[test]
fn mais_do_grupo_cria_a_conversa_vinculada_a_worktree() {
    use crate::sources::git::worktrees;
    let base = std::env::temp_dir().join(format!("prumo-grupo-{}", uuid::Uuid::new_v4()));
    let projeto = worktrees::test_repository(&base);
    let pasta = base.join("tarefa");
    worktrees::create(&projeto, "tarefa/exemplo", "HEAD", &pasta).unwrap();
    let lista = worktrees::inventory(&projeto).unwrap();
    let pasta = lista.trees[1].path.clone();

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut config = Config::default();
    config.add_project(&projeto);
    let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
    // Sem inventário não cria nada, para a conversa não nascer na pasta principal.
    app.new_chat_in(&projeto, pasta.clone());
    assert!(app.chats.is_empty());
    app.worktrees.set_inventory(projeto.clone(), lista);
    app.new_chat_in(&projeto, pasta.clone());
    let (_, id) = app.selected().cloned().unwrap();
    assert_eq!(app.chats[&id].cwd, pasta);
    assert_eq!(app.binding(&id).unwrap().checkout, pasta);

    // O "+" do cabeçalho pede exatamente essa ação.
    let mut tela = tres_grupos();
    let pos = tela
        .quadro(vec![])
        .into_iter()
        .find(|(t, _)| t == "tarefa/exemplo")
        .unwrap()
        .1;
    tela.quadro(vec![egui::Event::PointerMoved(pos)]);
    tela.quadro(vec![]);
    let projeto_fixo = PathBuf::from(PROJETO);
    let chave = PathBuf::from(r"C:\prumo-teste-inexistente\tarefa");
    let id = egui::Id::unique(("worktree_section", projeto_fixo.as_path(), chave));
    assert!(tela.ctx.read_response(id.with("nova")).is_some());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn pr_do_cabecalho_e_o_da_branch_e_do_commit_da_worktree() {
    use crate::sources::github::{BranchPr, CheckSummary, PullRequest};
    let pr = |number: u64, branch: &str, state: &str, oid: &str| BranchPr {
        pr: PullRequest {
            number,
            title: "Exemplo".into(),
            state: state.into(),
            head_ref: branch.into(),
            is_draft: false,
            review_decision: None,
            checks: CheckSummary::default(),
            url: String::new(),
            updated_at: None,
        },
        head_oid: oid.into(),
    };
    let mut tela = tres_grupos();
    let git = |oid: &str| crate::sources::git::GitStatus {
        branch: Some("tarefa/exemplo".into()),
        head_oid: Some(oid.into()),
        ..Default::default()
    };
    let alvo = ["#7", "#8", "#8 mesclado"];
    tela.app.worktrees.prs.set(
        PROJETO.into(),
        vec![
            pr(7, "outra-branch", "OPEN", "aaa"),
            pr(8, "tarefa/exemplo", "MERGED", "aaa"),
        ],
    );
    tela.git_da_tarefa(git("aaa"));
    assert_eq!(tela.visiveis(&alvo), ["#8 mesclado"]);
    tela.git_da_tarefa(git("bbb"));
    assert!(tela.visiveis(&alvo).is_empty(), "commit depois do merge");
}
