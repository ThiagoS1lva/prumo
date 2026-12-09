use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::Provider;

use super::crud::{
    SkillDirs, create_skill, disable_skill, enable_skill, import_skill_dir, remove_skill,
    update_skill_markdown, validate_skill_folder_name,
};
use super::{SkillScope, folder_fingerprint, read_skill_dir};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("prumo-{prefix}-{pid}-{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn dirs(&self) -> SkillDirs {
        SkillDirs {
            active_root: self.0.join("active"),
            disabled_root: self.0.join("disabled"),
            backup_root: self.0.join("backup"),
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ciclo_completo_do_caso_representativo_com_anexo_e_backup() {
    let tmp = TempDir::new("skills-ciclo");
    let dirs = tmp.dirs();

    let v1 = "---\nname: skill-exemplo\ndescription: \"Skill representativa.\"\nargument-hint: \"[alvo]\"\n---\n\n# V1\n";
    let created = create_skill(
        &dirs,
        "skill-exemplo",
        v1,
        &[("scripts/helper.txt", b"conteudo auxiliar\n")],
    )
    .unwrap();

    // 1. Leitura inicial
    let entry = read_skill_dir(&created, Provider::Claude, SkillScope::Global, true)
        .unwrap()
        .expect("skill deve ser lida");
    assert_eq!(entry.name, "skill-exemplo");
    assert_eq!(entry.folder, "skill-exemplo");
    assert_eq!(entry.description, "Skill representativa.");
    assert_eq!(entry.argument_hint.as_deref(), Some("[alvo]"));
    assert_eq!(entry.extra_files, vec!["scripts/helper.txt"]);
    assert!(entry.enabled);
    assert!(!entry.readonly);
    let fp_v1 = entry.fingerprint.clone();

    // 2. Edição atualiza hash, preserva anexo e gera backup
    let v2 = "---\nname: skill-exemplo\ndescription: \"Versão editada.\"\n---\n\n# V2\n";
    update_skill_markdown(&dirs, "skill-exemplo", v2).unwrap();
    let edited = read_skill_dir(&created, Provider::Claude, SkillScope::Global, true)
        .unwrap()
        .unwrap();
    assert_eq!(edited.description, "Versão editada.");
    assert_eq!(edited.extra_files, vec!["scripts/helper.txt"]);
    assert_ne!(edited.fingerprint, fp_v1);
    assert_eq!(fs::read_dir(&dirs.backup_root).unwrap().count(), 1);

    // 3. Desativar move pasta inteira sem perder anexos
    let disabled_path = disable_skill(&dirs, "skill-exemplo").unwrap();
    assert!(!created.exists());
    let disabled = read_skill_dir(&disabled_path, Provider::Claude, SkillScope::Global, false)
        .unwrap()
        .unwrap();
    assert!(!disabled.enabled);
    assert_eq!(disabled.fingerprint, edited.fingerprint);

    // 4. Reativar devolve para active_root com o mesmo hash
    let reenabled_path = enable_skill(&dirs, "skill-exemplo").unwrap();
    assert_eq!(reenabled_path, created);
    assert_eq!(
        folder_fingerprint(&reenabled_path).unwrap(),
        edited.fingerprint
    );

    // 5. Remover apaga da pasta ativa e preserva backup
    remove_skill(&dirs, "skill-exemplo", true).unwrap();
    assert!(!created.exists());
    assert!(fs::read_dir(&dirs.backup_root).unwrap().count() >= 2);
}

#[test]
fn importa_pasta_com_anexos_e_recusa_duplicata_case_insensitive() {
    let tmp = TempDir::new("skills-import");
    let dirs = tmp.dirs();

    let src = tmp.0.join("origem").join("minha-skill");
    fs::create_dir_all(src.join("assets")).unwrap();
    fs::write(
        src.join("SKILL.md"),
        "---\nname: minha-skill\ndescription: \"Importada\"\n---\n",
    )
    .unwrap();
    fs::write(src.join("assets").join("modelo.txt"), "ok").unwrap();

    let imported = import_skill_dir(&dirs, &src, None).unwrap();
    let entry = read_skill_dir(&imported, Provider::Antigravity, SkillScope::Global, true)
        .unwrap()
        .unwrap();
    assert_eq!(entry.extra_files, vec!["assets/modelo.txt"]);

    // Colisão case-insensitive (importante no Windows)
    let dup = import_skill_dir(&dirs, &src, Some("MINHA-SKILL"));
    assert!(dup.is_err());
}

#[test]
fn rejeita_nomes_de_pasta_invalidos_e_limita_backups_a_cinco() {
    assert!(validate_skill_folder_name("").is_err());
    assert!(validate_skill_folder_name("..").is_err());
    assert!(validate_skill_folder_name("../escape").is_err());
    assert!(validate_skill_folder_name("a/b").is_err());
    assert!(validate_skill_folder_name("nome.").is_err());
    assert_eq!(
        validate_skill_folder_name("skill-ok_1").unwrap(),
        "skill-ok_1"
    );

    let tmp = TempDir::new("skills-backups");
    let dirs = tmp.dirs();
    create_skill(&dirs, "skill-bkp", "---\nname: skill-bkp\n---\n", &[]).unwrap();
    for i in 0..7 {
        update_skill_markdown(
            &dirs,
            "skill-bkp",
            &format!("---\nname: skill-bkp\n---\nversao {i}\n"),
        )
        .unwrap();
    }
    let count = fs::read_dir(&dirs.backup_root).unwrap().count();
    assert_eq!(count, 5);
}

#[test]
fn descobre_skills_dos_tres_providers_com_escopos_desativadas_e_dedupe() {
    use super::discover::{ProviderSkillRoots, discover_all_skills};

    let tmp = TempDir::new("skills-discover");
    let root = &tmp.0;
    let claude = root.join("claude");
    let codex = root.join("codex");
    let home = root.join("home");
    let prumo = root.join("prumo-skills");
    let cwd = root.join("projeto-exemplo");

    let write = |base: &std::path::Path, folder: &str, name: &str| {
        let dir = base.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: \"Desc {name}\"\n---\n"),
        )
        .unwrap();
    };

    // Claude: global, projeto, legado somente leitura e desativada
    write(&claude.join("skills"), "s-claude", "s-claude");
    write(&cwd.join(".claude").join("skills"), "s-proj-c", "s-proj-c");
    fs::create_dir_all(claude.join("commands")).unwrap();
    fs::write(claude.join("commands").join("cmd-legado.md"), "# Legado\n").unwrap();
    write(
        &prumo.join("disabled").join("claude"),
        "s-desligada",
        "s-desligada",
    );

    // Antigravity: própria + ~/.agents/skills (com nome duplicado que deve ser deduplicado) + builtin
    write(
        &home.join(".gemini").join("config").join("skills"),
        "s-agy",
        "s-agy",
    );
    write(&home.join(".agents").join("skills"), "s-agy", "s-agy");
    write(&home.join(".agents").join("skills"), "s-shared", "s-shared");
    write(
        &home
            .join(".gemini")
            .join("antigravity-cli")
            .join("builtin")
            .join("skills"),
        "s-builtin",
        "s-builtin",
    );

    // Codex: própria + ~/.agents/skills + projeto .agents/skills
    write(&codex.join("skills"), "s-codex", "s-codex");
    write(
        &cwd.join(".agents").join("skills"),
        "s-proj-agents",
        "s-proj-agents",
    );

    let roots = ProviderSkillRoots {
        claude_dir: Some(claude),
        codex_home: Some(codex),
        home_dir: Some(home),
        prumo_skills_dir: prumo,
    };

    let all = discover_all_skills(&roots, Some(&cwd));

    // Claude
    let claude_entries: Vec<_> = all
        .iter()
        .filter(|e| e.provider == Provider::Claude)
        .collect();
    assert!(claude_entries.iter().any(|e| e.name == "s-claude"
        && e.scope == SkillScope::Global
        && e.enabled
        && !e.readonly));
    assert!(
        claude_entries
            .iter()
            .any(|e| e.name == "s-proj-c" && e.scope == SkillScope::Project)
    );
    assert!(
        claude_entries
            .iter()
            .any(|e| e.name == "cmd-legado" && !e.readonly)
    );
    assert!(
        claude_entries
            .iter()
            .any(|e| e.name == "s-desligada" && !e.enabled)
    );

    // Antigravity: s-agy aparece só 1 vez (deduplicada); s-shared e s-builtin presentes
    let agy_entries: Vec<_> = all
        .iter()
        .filter(|e| e.provider == Provider::Antigravity)
        .collect();
    assert_eq!(agy_entries.iter().filter(|e| e.name == "s-agy").count(), 1);
    assert!(
        agy_entries
            .iter()
            .any(|e| e.name == "s-shared" && e.scope == SkillScope::Global)
    );
    assert!(
        agy_entries
            .iter()
            .any(|e| e.name == "s-builtin" && e.scope == SkillScope::Builtin && e.readonly)
    );

    // Codex: própria, shared e projeto .agents/skills
    let codex_entries: Vec<_> = all
        .iter()
        .filter(|e| e.provider == Provider::Codex)
        .collect();
    assert!(
        codex_entries
            .iter()
            .any(|e| e.name == "s-codex" && e.scope == SkillScope::Global)
    );
    assert!(
        codex_entries
            .iter()
            .any(|e| e.name == "s-shared" && e.scope == SkillScope::Global)
    );
    assert!(
        codex_entries
            .iter()
            .any(|e| e.name == "s-proj-agents" && e.scope == SkillScope::Project)
    );
}
