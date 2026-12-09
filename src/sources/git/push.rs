//! Envia o commit exibido no painel para a referência de destino explícita.

use super::{GitStatus, SourceError, git, probe, status};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushTarget {
    Upstream(String),
    Publish(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Sent,
    Published,
    PublishedWithoutUpstream,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRequest {
    pub branch: String,
    pub oid: String,
    pub target: PushTarget,
}

impl PushRequest {
    pub fn from_status(status: &GitStatus) -> Option<Self> {
        if status.ahead == 0 || status.behind != 0 || status.conflicts != 0 {
            return None;
        }
        Some(Self {
            branch: status.branch.clone()?,
            oid: status.head_oid.clone()?,
            target: PushTarget::Upstream(status.upstream.clone()?),
        })
    }

    pub fn publish(status: &GitStatus, remote: &str) -> Option<Self> {
        if !status.publish_remotes.iter().any(|name| name == remote) {
            return None;
        }
        Some(Self {
            branch: status.branch.clone()?,
            oid: status.head_oid.clone()?,
            target: PushTarget::Publish(remote.to_owned()),
        })
    }

    pub fn destination(&self) -> String {
        match &self.target {
            PushTarget::Upstream(upstream) => upstream.clone(),
            PushTarget::Publish(remote) => format!("{remote}/{}", self.branch),
        }
    }
}

pub fn push(project: &Path, request: &PushRequest) -> Result<PushOutcome, SourceError> {
    let current = status(project)?.and_then(|status| match &request.target {
        PushTarget::Upstream(_) => PushRequest::from_status(&status),
        PushTarget::Publish(remote) => PushRequest::publish(&status, remote),
    });
    if current.as_ref() != Some(request) {
        return Err(SourceError::new("A branch, o commit ou o destino mudou."));
    }

    let branch_ref = format!("refs/heads/{}", request.branch);
    match &request.target {
        PushTarget::Upstream(_) => {
            let (remote, destination) = upstream_target(project, &branch_ref)?;
            send(project, request, &remote, &destination, false)?;
            Ok(PushOutcome::Sent)
        }
        PushTarget::Publish(remote) => {
            send(project, request, remote, &branch_ref, true)?;
            let upstream = format!("--set-upstream-to={remote}/{}", request.branch);
            let tracked = checked_git(
                project,
                &["branch", &upstream, "--", &request.branch],
                Duration::from_secs(20),
            );
            Ok(if tracked.is_ok_and(|out| out.success) {
                PushOutcome::Published
            } else {
                PushOutcome::PublishedWithoutUpstream
            })
        }
    }
}

fn upstream_target(project: &Path, branch_ref: &str) -> Result<(String, String), SourceError> {
    let target = git(
        project,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(upstream:remotename)%09%(upstream:remoteref)",
            branch_ref,
        ],
    )?;
    let target = target.lines().find_map(|line| {
        let (reference, target) = line.split_once('\t')?;
        (reference == branch_ref).then_some(target)
    });
    let Some((remote, destination)) = target.and_then(|target| target.split_once('\t')) else {
        return Err(SourceError::new(
            "O destino configurado não está disponível.",
        ));
    };
    if remote.is_empty() || remote == "." || !destination.starts_with("refs/heads/") {
        return Err(SourceError::new(
            "O destino não aponta para uma branch remota.",
        ));
    }
    Ok((remote.to_owned(), destination.to_owned()))
}

fn send(
    project: &Path,
    request: &PushRequest,
    remote: &str,
    destination: &str,
    create: bool,
) -> Result<(), SourceError> {
    let urls = git(
        project,
        &["remote", "get-url", "--push", "--all", "--", remote],
    )?;
    if urls.lines().count() != 1 {
        return Err(SourceError::new(
            "O remoto precisa ter exatamente um destino de push.",
        ));
    }
    let mut args = vec![
        "push",
        "--porcelain",
        "--no-follow-tags",
        "--recurse-submodules=no",
    ];
    // A primeira publicação só pode criar a referência se ela ainda não existir.
    let absent = format!("--force-with-lease={destination}:");
    if create {
        args.push(&absent);
    }
    let refspec = format!("{}:{destination}", request.oid);
    args.extend(["--", remote, &refspec]);
    let out = checked_git(project, &args, Duration::from_secs(90))?;
    if out.success {
        Ok(())
    } else {
        // Mostra os status do porcelain e evita repetir URLs da linha de erro do transporte.
        let details = out
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix("!\t"))
            .collect::<Vec<_>>()
            .join("\n");
        Err(SourceError::with_raw("O Git recusou o envio.", details))
    }
}

fn checked_git(
    project: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<probe::ProbeOutput, SourceError> {
    probe::run_with(
        "git",
        args,
        project,
        &[("GIT_TERMINAL_PROMPT", OsStr::new("0"))],
        timeout,
        probe::OnTimeout::KillTree,
    )
    .map_err(|error| error.into_source_error("git"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(dir: &Path, args: &[&str]) -> String {
        git(dir, args).unwrap_or_else(|error| panic!("{args:?}: {error:?}"))
    }

    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("prumo-push-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn repository() -> (TestDir, TestDir) {
        let local = TestDir::new();
        let remote = TestDir::new();
        command(remote.path(), &["init", "--bare"]);
        command(local.path(), &["init", "-b", "main"]);
        command(local.path(), &["config", "user.name", "Prumo Test"]);
        command(
            local.path(),
            &["config", "user.email", "prumo@example.test"],
        );
        command(local.path(), &["config", "commit.gpgsign", "false"]);
        command(
            local.path(),
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        command(local.path(), &["commit", "--allow-empty", "-m", "initial"]);
        (local, remote)
    }

    #[test]
    fn publica_no_remoto_escolhido_e_configura_upstream() {
        let (local, remote) = repository();
        let dir = local.path();
        let other = TestDir::new();
        command(other.path(), &["init", "--bare"]);
        command(
            dir,
            &["remote", "add", "outro", other.path().to_str().unwrap()],
        );
        let state = status(dir).unwrap().unwrap();
        assert_eq!(state.publish_remotes.len(), 2);
        let request = PushRequest::publish(&state, "outro").unwrap();
        assert_eq!(push(dir, &request), Ok(PushOutcome::Published));
        let state = status(dir).unwrap().unwrap();
        assert_eq!(state.upstream.as_deref(), Some("outro/main"));
        assert!(command(remote.path(), &["for-each-ref", "refs/heads"]).is_empty());
        assert_eq!(
            command(other.path(), &["rev-parse", "refs/heads/main"]).trim(),
            request.oid
        );
    }

    #[test]
    fn publicar_nao_atualiza_branch_remota_que_ja_existe() {
        let (local, remote) = repository();
        let dir = local.path();
        command(dir, &["push", "origin", "main"]);
        let before = command(remote.path(), &["rev-parse", "refs/heads/main"]);
        command(dir, &["commit", "--allow-empty", "-m", "local"]);
        let request = PushRequest::publish(&status(dir).unwrap().unwrap(), "origin").unwrap();
        assert!(push(dir, &request).is_err());
        assert_eq!(
            command(remote.path(), &["rev-parse", "refs/heads/main"]),
            before
        );
        assert!(status(dir).unwrap().unwrap().upstream.is_none());
    }

    #[test]
    fn push_usa_commit_e_destino_exibidos_e_rejeita_estado_antigo() {
        let (local, remote) = repository();
        let dir = local.path();
        command(dir, &["push", "-u", "origin", "HEAD:refs/heads/trunk"]);
        command(dir, &["commit", "--allow-empty", "-m", "second"]);
        let request = PushRequest::from_status(&status(dir).unwrap().unwrap()).unwrap();
        command(dir, &["switch", "-c", "other"]);
        assert!(push(dir, &request).is_err());
        assert_ne!(
            command(remote.path(), &["rev-parse", "refs/heads/trunk"]).trim(),
            request.oid
        );
        command(dir, &["switch", "main"]);
        push(dir, &request).unwrap();
        assert_eq!(
            command(remote.path(), &["rev-parse", "refs/heads/trunk"]).trim(),
            request.oid
        );
        assert_eq!(status(dir).unwrap().unwrap().ahead, 0);
        assert!(push(dir, &request).is_err());
    }

    #[test]
    fn push_rejeitado_preserva_os_commits_locais() {
        let (local, remote) = repository();
        let dir = local.path();
        command(dir, &["push", "-u", "origin", "main"]);
        let before = command(remote.path(), &["rev-parse", "refs/heads/main"]);
        // O remoto avança por fora sem atualizar a referência de rastreamento local.
        let other = TestDir::new();
        command(
            other.path(),
            &["clone", "-b", "main", remote.path().to_str().unwrap(), "."],
        );
        command(
            other.path(),
            &[
                "-c",
                "user.name=Prumo Test",
                "-c",
                "user.email=prumo@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "remote",
            ],
        );
        command(other.path(), &["push", "origin", "main"]);
        let advanced = command(remote.path(), &["rev-parse", "refs/heads/main"]);
        assert_ne!(before, advanced);
        command(dir, &["commit", "--allow-empty", "-m", "local"]);
        let request = PushRequest::from_status(&status(dir).unwrap().unwrap()).unwrap();
        assert!(push(dir, &request).is_err());
        assert_eq!(
            status(dir).unwrap().unwrap().head_oid.as_deref(),
            Some(request.oid.as_str())
        );
        assert_eq!(
            command(remote.path(), &["rev-parse", "refs/heads/main"]),
            advanced
        );
    }
}
