use super::*;
use crate::sources::github::{CheckSummary, PullRequest};

struct Cena {
    base: PathBuf,
    projeto: PathBuf,
}

impl Drop for Cena {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Prumo",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Repositório descartável com uma worktree por nome, cada uma com um commit só dela (como fica
/// depois de um squash merge: a principal não contém esse commit).
fn cena(nomes: &[&str]) -> Cena {
    let base = std::env::temp_dir().join(format!("prumo-limpeza-{}", uuid::Uuid::new_v4()));
    let projeto = worktrees::test_repository(&base);
    for nome in nomes {
        let pasta = base.join(nome);
        worktrees::create(&projeto, &format!("tarefa/{nome}"), "HEAD", &pasta).unwrap();
        std::fs::write(pasta.join("novo.txt"), nome).unwrap();
        git(&pasta, &["add", "novo.txt"]);
        git(&pasta, &["commit", "-qm", nome]);
    }
    Cena { base, projeto }
}

impl Cena {
    fn pasta(&self, nome: &str) -> PathBuf {
        self.base.join(nome)
    }

    fn pr(&self, nome: &str, state: &str) -> BranchPr {
        BranchPr {
            pr: PullRequest {
                number: 1,
                title: nome.into(),
                state: state.into(),
                head_ref: format!("tarefa/{nome}"),
                is_draft: false,
                review_decision: None,
                checks: CheckSummary::default(),
                url: String::new(),
                updated_at: None,
            },
            head_oid: worktrees::head(&self.pasta(nome)).unwrap(),
        }
    }

    fn pagina(&self, prs: &[BranchPr]) -> Page {
        let list = worktrees::inventory(&self.projeto).unwrap();
        let mut page = Page::default();
        page.apply(Outcome::Scanned(Ok(candidates(&list, prs))));
        page
    }

    fn branch_existe(&self, nome: &str) -> bool {
        git(
            &self.projeto,
            &["branch", "--list", &format!("tarefa/{nome}")],
        )
        .contains(nome)
    }
}

fn livre(_: &Path) -> bool {
    false
}

fn nomes(page: &Page) -> Vec<String> {
    let found = page.found.as_ref().unwrap().as_ref().unwrap();
    let nome = |c: &Candidate| c.tree.branch.clone().unwrap();
    found.iter().map(nome).collect()
}

#[test]
fn so_entra_worktree_mesclada_no_commit_em_que_esta() {
    let cena = cena(&["pronta", "aberta", "seguiu", "sem-pr"]);
    let prs = [
        cena.pr("pronta", "MERGED"),
        cena.pr("aberta", "OPEN"),
        cena.pr("seguiu", "MERGED"),
    ];
    // Commit depois do merge: a branch foi reaproveitada.
    git(
        &cena.pasta("seguiu"),
        &["commit", "--allow-empty", "-qm", "depois"],
    );
    let page = cena.pagina(&prs);
    assert_eq!(nomes(&page), ["tarefa/pronta"]);

    let items = page.selected(&livre);
    assert_eq!(items.len(), 1, "sem arquivos locais já vem marcada");
    let results = run(&cena.projeto, &items);
    assert!(results[0].1.is_ok(), "{:?}", results[0].1);
    assert!(!cena.pasta("pronta").exists());
    assert!(cena.branch_existe("pronta"), "a branch é mantida");
    for nome in ["aberta", "seguiu", "sem-pr"] {
        assert!(cena.pasta(nome).join("novo.txt").exists());
    }
}

#[test]
fn ignorados_exigem_aceite_e_alteracoes_bloqueiam() {
    let cena = cena(&["ignorados", "alterada", "arquivo-novo"]);
    std::fs::write(cena.pasta("ignorados").join("ignorado.txt"), "segredo").unwrap();
    std::fs::write(cena.pasta("alterada").join("novo.txt"), "mudou").unwrap();
    std::fs::write(cena.pasta("arquivo-novo").join("outro.txt"), "x").unwrap();
    let prs = ["ignorados", "alterada", "arquivo-novo"].map(|n| cena.pr(n, "MERGED"));
    let mut page = cena.pagina(&prs);
    assert_eq!(nomes(&page).len(), 3, "as bloqueadas aparecem com o motivo");
    assert!(page.selected(&livre).is_empty(), "nada marcado sozinho");

    let found = page.found.as_ref().unwrap().as_ref().unwrap().clone();
    for c in &found {
        page.toggle(&c.tree.path);
    }
    let items = page.selected(&livre);
    assert_eq!(items.len(), 1, "marcar uma bloqueada não a libera");
    assert_eq!(items[0].accepted, ["ignorado.txt"]);
    assert!(page.selected(&|_| true).is_empty(), "em uso no Prumo");

    let results = run(&cena.projeto, &items);
    assert!(results[0].1.is_ok(), "{:?}", results[0].1);
    assert!(!cena.pasta("ignorados").exists());
    assert!(cena.branch_existe("ignorados"));
    assert_eq!(
        std::fs::read_to_string(cena.pasta("alterada").join("novo.txt")).unwrap(),
        "mudou"
    );
    assert!(cena.pasta("arquivo-novo").join("outro.txt").exists());
}

#[test]
fn reconfere_antes_de_remover_e_uma_falha_nao_para_o_lote() {
    let cena = cena(&["a-env", "b-commit", "c-limpa"]);
    let prs = ["a-env", "b-commit", "c-limpa"].map(|n| cena.pr(n, "MERGED"));
    let items = cena.pagina(&prs).selected(&livre);
    assert_eq!(items.len(), 3);
    // Tudo mudou entre a revisão e o clique.
    let env = cena.pasta("a-env").join("ignorado.txt");
    std::fs::write(&env, "segredo").unwrap();
    git(
        &cena.pasta("b-commit"),
        &["commit", "--allow-empty", "-qm", "depois"],
    );
    let results = run(&cena.projeto, &items);
    let ok: Vec<bool> = results.iter().map(|(_, r)| r.is_ok()).collect();
    assert_eq!(ok, [false, false, true]);
    assert_eq!(std::fs::read_to_string(env).unwrap(), "segredo");
    assert!(cena.pasta("b-commit").exists());
    assert!(!cena.pasta("c-limpa").exists());
}

#[test]
fn worktree_dentro_de_outra_impede_a_remocao() {
    let cena = cena(&["fora"]);
    let dentro = cena.pasta("fora").join("ignorado.txt");
    git(
        &cena.projeto,
        &["worktree", "add", "--detach", dentro.to_str().unwrap()],
    );
    let page = cena.pagina(&[cena.pr("fora", "MERGED")]);
    assert!(
        page.found.as_ref().unwrap().as_ref().unwrap()[0]
            .check
            .is_err()
    );
    assert!(dentro.join(".git").exists());
}

#[test]
fn pasta_presa_por_um_processo_nao_e_dada_como_removida() {
    let cena = cena(&["presa"]);
    let items = cena.pagina(&[cena.pr("presa", "MERGED")]).selected(&livre);
    let mut preso = std::process::Command::new("ping")
        .args(["-n", "30", "127.0.0.1"])
        .current_dir(cena.pasta("presa"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let results = run(&cena.projeto, &items);
    let sobrou = cena.pasta("presa").exists();
    let _ = preso.kill();
    let _ = preso.wait();
    assert_eq!(results[0].1.is_err(), sobrou, "o resultado diz a verdade");
    assert!(cena.branch_existe("presa"));
}

#[test]
fn lista_longa_de_ignorados_e_resumida() {
    let names: Vec<String> = (0..10).map(|i| format!("a{i}")).collect();
    let text = ignored_text(&names, Language::PtBr);
    assert!(text.ends_with("a7 e mais 2"), "{text}");
}

/// Desenha a página e devolve os textos com a posição, mais a escolha feita no quadro.
fn quadro(
    ctx: &egui::Context,
    page: &Page,
    events: Vec<egui::Event>,
    lang: Language,
) -> (Vec<(String, egui::Pos2)>, Option<Choice>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(520.0, 700.0),
        )),
        events,
        ..Default::default()
    };
    let mut choice = None;
    let mut out = ctx.run_ui(input, |ui| {
        choice = draw(ui, page, 380.0, false, &livre, lang);
    });
    out.textures_delta.clear();
    fn coletar(shape: &egui::Shape, textos: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => {
                textos.push((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.0));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| coletar(s, textos)),
            _ => {}
        }
    }
    let mut textos = Vec::new();
    for clipped in &out.shapes {
        coletar(&clipped.shape, &mut textos);
    }
    (textos, choice)
}

fn clicar(ctx: &egui::Context, page: &Page, texto: &str) -> Option<Choice> {
    let (textos, _) = quadro(ctx, page, vec![], Language::PtBr);
    let pos = textos.iter().find(|(t, _)| t == texto).expect(texto).1;
    quadro(
        ctx,
        page,
        vec![egui::Event::PointerMoved(pos)],
        Language::PtBr,
    );
    let mut choice = None;
    for pressed in [true, false] {
        let event = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        choice = quadro(ctx, page, vec![event], Language::PtBr).1.or(choice);
    }
    choice
}

#[test]
fn tela_lista_o_que_sera_apagado_e_so_remove_o_marcado() {
    let cena = cena(&["ignorados", "limpa"]);
    std::fs::write(cena.pasta("ignorados").join("ignorado.txt"), "x").unwrap();
    let mut page = cena.pagina(&["ignorados", "limpa"].map(|n| cena.pr(n, "MERGED")));
    let ctx = egui::Context::default();
    let tem = |page: &Page, lang, texto: &str| {
        let (textos, _) = quadro(&ctx, page, vec![], lang);
        textos.iter().any(|(t, _)| t == texto)
    };
    assert!(tem(&page, Language::PtBr, "ignorado.txt"));
    assert!(tem(&page, Language::PtBr, "Remover 1 worktree"));
    assert!(tem(&page, Language::En, "Remove 1 worktree"));

    let escolha = clicar(&ctx, &page, "tarefa/ignorados  #1");
    let Some(Choice::Toggle(path)) = escolha else {
        panic!("a caixa não respondeu ao clique");
    };
    page.toggle(&path);
    assert!(tem(&page, Language::PtBr, "Remover 2 worktrees"));
    assert!(matches!(
        clicar(&ctx, &page, "Remover 2 worktrees"),
        Some(Choice::Clean)
    ));

    let results = run(&cena.projeto, &page.selected(&livre));
    page.apply(Outcome::Cleaned(results));
    assert!(tem(&page, Language::PtBr, "Removida."));
    assert!(page.selected(&livre).is_empty());
}

#[test]
fn menu_conta_so_as_mescladas_fora_da_orquestracao() {
    let cena = cena(&["pronta", "aberta"]);
    let interna = crate::config::data_dir()
        .unwrap()
        .join("orchestration")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(interna.parent().unwrap()).unwrap();
    worktrees::create(&cena.projeto, "tarefa/interna", "HEAD", &interna).unwrap();
    let mut prs = vec![cena.pr("pronta", "MERGED"), cena.pr("aberta", "OPEN")];
    let mut da_interna = cena.pr("pronta", "MERGED");
    da_interna.pr.head_ref = "tarefa/interna".into();
    da_interna.head_oid = worktrees::head(&interna).unwrap();
    prs.push(da_interna);

    let list = worktrees::inventory(&cena.projeto).unwrap();
    let git: HashMap<_, _> = list
        .trees
        .iter()
        .map(|tree| {
            let status = crate::sources::git::GitStatus {
                head_oid: worktrees::head(&tree.path).ok(),
                ..Default::default()
            };
            let result = Ok(Some(status));
            let at = chrono::Utc::now();
            (tree.path.clone(), GitEntry { result, at })
        })
        .collect();
    let mut state = State::new(egui::Context::default());
    state.set_inventory(cena.projeto.clone(), list);
    assert_eq!(state.merged_count(&cena.projeto, &git), 0, "sem PRs lidos");
    state.prs.set(cena.projeto.clone(), prs);
    let total = state.merged_count(&cena.projeto, &git);
    std::fs::remove_dir_all(&interna).unwrap();
    assert_eq!(total, 1);
}
