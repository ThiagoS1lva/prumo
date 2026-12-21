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
