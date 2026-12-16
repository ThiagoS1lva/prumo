//! Painel lateral único da direita: só um conteúdo aberto por vez.
//!
//! `Files` junta Alterações e o leitor de `.md`, que continuam com os próprios estados
//! (`changes.open` e `md_viewer.open`) e viram abas quando os dois estão abertos. Abrir GitHub ou
//! Cotas ou Terminal esconde `Files` sem fechá-los. O cabeçalho traz Alterações de volta.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidePane {
    /// Alterações e/ou o leitor de `.md`.
    Files,
    Github,
    Usage,
    Terminal,
    Orchestration,
}

/// Alternar um painel pelo cabeçalho: o mesmo recolhe, outro troca.
pub fn toggle(current: Option<SidePane>, target: SidePane) -> Option<SidePane> {
    if current == Some(target) {
        None
    } else {
        Some(target)
    }
}

/// Ajusta o painel quando Alterações ou o leitor de `.md` abrem ou fecham (o par é
/// `(alterações, md)`). Abrir qualquer um deles mostra `Files`; com os dois fechados, `Files`
/// some.
pub fn follow_files(
    current: Option<SidePane>,
    before: (bool, bool),
    now: (bool, bool),
) -> Option<SidePane> {
    let opened = (now.0 && !before.0) || (now.1 && !before.1);
    if opened {
        Some(SidePane::Files)
    } else if current == Some(SidePane::Files) && !now.0 && !now.1 {
        None
    } else {
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternar_o_mesmo_fecha_e_outro_troca() {
        assert_eq!(toggle(None, SidePane::Usage), Some(SidePane::Usage));
        assert_eq!(toggle(Some(SidePane::Usage), SidePane::Usage), None);
        assert_eq!(
            toggle(Some(SidePane::Usage), SidePane::Github),
            Some(SidePane::Github)
        );
        assert_eq!(
            toggle(Some(SidePane::Files), SidePane::Github),
            Some(SidePane::Github)
        );
    }

    #[test]
    fn abrir_alteracoes_ou_md_mostra_files() {
        // Com Cotas aberto, abrir um `.md` troca para `Files`.
        assert_eq!(
            follow_files(Some(SidePane::Usage), (false, false), (false, true)),
            Some(SidePane::Files)
        );
        // Abrir um `.md` com Alterações aberto continua em `Files` (as abas aparecem).
        assert_eq!(
            follow_files(Some(SidePane::Files), (true, false), (true, true)),
            Some(SidePane::Files)
        );
        // Abrir Alterações escondido atrás do GitHub também traz `Files`.
        assert_eq!(
            follow_files(Some(SidePane::Github), (false, true), (true, true)),
            Some(SidePane::Files)
        );
    }

    #[test]
    fn fechar_os_dois_fecha_files_mas_nao_os_outros() {
        assert_eq!(
            follow_files(Some(SidePane::Files), (true, false), (false, false)),
            None
        );
        // Fechar um dos dois deixa o outro à mostra.
        assert_eq!(
            follow_files(Some(SidePane::Files), (true, true), (false, true)),
            Some(SidePane::Files)
        );
        // Fechar Alterações escondido não mexe no GitHub aberto.
        assert_eq!(
            follow_files(Some(SidePane::Github), (true, false), (false, false)),
            Some(SidePane::Github)
        );
    }
}
