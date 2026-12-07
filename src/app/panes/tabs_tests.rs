use super::*;

fn conv(id: &str) -> Conversation {
    (Provider::Claude, id.to_string())
}

fn ids(pane: &Pane) -> Vec<Option<String>> {
    (0..pane.tab_count())
        .map(|k| pane.tab_conversation(k).map(|(_, id)| id.clone()))
        .collect()
}

/// Um painel com as abas a, b e c, e a `b` à vista.
fn com_abas() -> Workspace {
    let mut ws = Workspace::default();
    ws.focused_mut().conversation = Some(conv("a"));
    ws.place(conv("b"), 0, DropZone::Center);
    ws.place(conv("c"), 0, DropZone::Center);
    ws.panes[0].activate(1);
    ws
}

#[test]
fn soltar_no_centro_abre_aba_nova_depois_da_ativa_e_mostra_ela() {
    let mut ws = Workspace::default();
    ws.focused_mut().conversation = Some(conv("a"));
    assert_eq!(ws.place(conv("b"), 0, DropZone::Center), 0);
    assert_eq!(ws.pane_count(), 1);
    let pane = &ws.panes[0];
    assert_eq!(pane.tab_count(), 2);
    assert_eq!(ids(pane), [Some("a".into()), Some("b".into())]);
    assert_eq!(pane.active_tab(), 1);
    assert_eq!(pane.conversation, Some(conv("b")));
    // A terceira entra logo depois da ativa.
    ws.panes[0].activate(0);
    ws.place(conv("c"), 0, DropZone::Center);
    assert_eq!(
        ids(&ws.panes[0]),
        [Some("a".into()), Some("c".into()), Some("b".into())]
    );
}

#[test]
fn painel_vazio_recebe_a_conversa_sem_abrir_aba() {
    let mut ws = Workspace::default();
    ws.place(conv("a"), 0, DropZone::Center);
    assert_eq!(ws.panes[0].tab_count(), 1);
    assert_eq!(ws.panes[0].conversation, Some(conv("a")));
}

#[test]
fn trocar_de_aba_leva_o_rascunho_de_cada_conversa_junto() {
    let mut ws = com_abas();
    ws.idle_mut("a").draft = "texto de a".into();
    ws.idle_mut("b").draft = "texto de b".into();
    ws.idle_mut("c").draft = "texto de c".into();
    // `b` está à vista: o rascunho dela é o do painel; os das outras ficam guardados nas abas.
    assert_eq!(ws.panes[0].idle.draft, "texto de b");
    ws.activate_tab(0, 2);
    assert_eq!(ws.panes[0].idle.draft, "texto de c");
    ws.activate_tab(0, 0);
    assert_eq!(ws.panes[0].idle.draft, "texto de a");
    for (id, texto) in [
        ("a", "texto de a"),
        ("b", "texto de b"),
        ("c", "texto de c"),
    ] {
        assert_eq!(ws.idle(id).draft, texto, "{id}");
    }
    // A ordem das abas não muda ao ativar.
    assert_eq!(
        ids(&ws.panes[0]),
        [Some("a".into()), Some("b".into()), Some("c".into())]
    );
}

#[test]
fn conversa_ja_aberta_em_outra_aba_so_vem_para_a_vista() {
    let mut ws = com_abas();
    ws.activate_tab(0, 0);
    assert_eq!(ws.place(conv("c"), 0, DropZone::Center), 0);
    assert_eq!(ws.panes[0].tab_count(), 3, "não abriu aba duplicada");
    assert_eq!(ws.panes[0].conversation, Some(conv("c")));
    // Mesmo vinda de outro painel e pelo caminho da sidebar.
    let mut ws = com_abas();
    ws.place(conv("d"), 0, DropZone::Right);
    assert_eq!(ws.focused_index(), 1);
    assert_eq!(ws.reveal(&conv("a")), Some(0));
    assert_eq!(ws.focused_index(), 0);
    assert_eq!(ws.panes[0].conversation, Some(conv("a")));
}

#[test]
fn fechar_a_aba_ativa_mostra_a_vizinha() {
    let mut ws = com_abas();
    assert!(ws.panes[0].close_tab(1));
    assert_eq!(ids(&ws.panes[0]), [Some("a".into()), Some("c".into())]);
    assert_eq!(
        ws.panes[0].conversation,
        Some(conv("c")),
        "vizinha da direita"
    );
    // Fechando a última da fila, mostra a da esquerda; ao sobrar uma só, as abas somem.
    assert!(ws.panes[0].close_tab(1));
    assert_eq!(ws.panes[0].conversation, Some(conv("a")));
    assert_eq!(ws.panes[0].tab_count(), 1);
    assert!(ws.panes[0].tabs.is_empty());
    assert!(!ws.panes[0].close_tab(0), "a última aba não fecha");
}

#[test]
fn fechar_uma_aba_escondida_nao_muda_a_ativa() {
    let mut ws = com_abas();
    ws.idle_mut("b").draft = "continua aqui".into();
    assert!(ws.panes[0].close_tab(0));
    assert_eq!(ids(&ws.panes[0]), [Some("b".into()), Some("c".into())]);
    assert_eq!(ws.panes[0].active_tab(), 0);
    assert_eq!(ws.panes[0].conversation, Some(conv("b")));
    assert_eq!(ws.idle("b").draft, "continua aqui");
}

#[test]
fn fechar_a_unica_aba_de_um_painel_fecha_o_painel_menos_o_ultimo() {
    let mut ws = Workspace::default();
    ws.focused_mut().conversation = Some(conv("a"));
    assert!(!ws.close_tab(0, 0), "o último painel não fecha");
    ws.place(conv("b"), 0, DropZone::Right);
    assert!(ws.close_tab(1, 0));
    assert_eq!(ws.pane_count(), 1);
    // Com abas, fecha só a aba.
    let mut ws = com_abas();
    assert!(ws.close_tab(0, 2));
    assert_eq!(ws.panes[0].tab_count(), 2);
    assert_eq!(ws.pane_count(), 1);
}

#[test]
fn nova_aba_vazia_fica_ao_lado_da_ativa_e_recebe_a_conversa_depois() {
    let mut ws = com_abas();
    ws.new_tab(0);
    assert_eq!(
        ids(&ws.panes[0]),
        [Some("a".into()), Some("b".into()), None, Some("c".into())]
    );
    assert!(ws.focused().conversation.is_none());
    // Uma conversa solta na aba vazia ocupa ela, sem abrir outra.
    ws.place(conv("d"), 0, DropZone::Center);
    assert_eq!(ws.panes[0].tab_count(), 4);
    assert_eq!(ws.panes[0].conversation, Some(conv("d")));
}

#[test]
fn renomear_e_apagar_valem_para_as_abas_escondidas() {
    let mut ws = com_abas();
    ws.rename_conversation(&conv("a"), conv("a2"));
    assert_eq!(
        ids(&ws.panes[0]),
        [Some("a2".into()), Some("b".into()), Some("c".into())]
    );
    ws.drop_conversations(|(_, id)| id == "c" || id == "b");
    assert_eq!(ids(&ws.panes[0]), [Some("a2".into())]);
    assert_eq!(ws.panes[0].conversation, Some(conv("a2")));
    ws.drop_conversations(|(_, id)| id == "a2");
    assert!(
        ws.panes[0].conversation.is_none(),
        "painel único fica vazio"
    );
}

#[test]
fn abas_contam_em_conversas_abertas_e_em_anexos() {
    let ws = com_abas();
    assert_eq!(ws.open_conversations().len(), 3);
    assert!(ws.pane_with(&conv("a")).is_some());
    assert!(ws.shows("b"));
    assert!(!ws.shows("a"), "só a aba ativa está à vista");
    let mut ws = ws;
    assert_eq!(ws.idle_attachment_lists_mut().count(), 3 + 1);
}

#[test]
fn faixa_so_e_precisa_com_mais_de_um_painel_ou_com_abas() {
    let mut ws = Workspace::default();
    ws.focused_mut().conversation = Some(conv("a"));
    assert!(!ws.needs_chrome());
    ws.place(conv("b"), 0, DropZone::Center);
    assert!(ws.needs_chrome());
    ws.close_tab(0, 1);
    assert!(!ws.needs_chrome());
    ws.place(conv("c"), 0, DropZone::Right);
    assert!(ws.needs_chrome());
}

#[test]
fn no_maximo_de_paineis_nova_conversa_ao_lado_abre_aba_vazia_sem_apagar_a_do_outro() {
    let mut ws = Workspace::default();
    ws.focused_mut().conversation = Some(conv("a"));
    for id in ["b", "c", "d"] {
        let n = ws.pane_count();
        ws.place(conv(id), n - 1, DropZone::Bottom);
    }
    // Quatro painéis. O foco volta ao 0 e a conversa nova ao lado cai numa aba do outro painel.
    ws.set_focus(0);
    let alvo = ws.open_empty_beside();
    assert_ne!(alvo, 0);
    let pane = &ws.panes[alvo];
    assert_eq!(pane.tab_count(), 2);
    assert!(
        pane.conversation.is_none(),
        "a aba nova está vazia e à vista"
    );
    assert!(
        pane.tab_conversation(0).is_some(),
        "a conversa antiga continua aberta"
    );
}

fn salvo(ws: &Workspace) -> SavedPanes {
    let texto = toml::to_string(&ws.to_saved()).unwrap();
    toml::from_str(&texto).unwrap()
}

#[test]
fn abas_sobrevivem_ao_salvar_e_restaurar_inclusive_num_painel_so() {
    let ws = com_abas();
    let saved = salvo(&ws);
    assert_eq!(saved.panes.len(), 1);
    assert_eq!(saved.panes[0].tabs.len(), 3);
    assert_eq!(saved.panes[0].active, 1);
    let volta = Workspace::from_saved(&saved, |_| true).expect("painel único com abas volta");
    assert_eq!(ids(&volta.panes[0]), ids(&ws.panes[0]));
    assert_eq!(volta.panes[0].conversation, Some(conv("b")));
    assert_eq!(volta.panes[0].active_tab(), 1);
}

#[test]
fn abas_em_dois_paineis_voltam_cada_uma_no_seu() {
    let mut ws = com_abas();
    ws.place(conv("d"), 0, DropZone::Right);
    ws.place(conv("e"), 1, DropZone::Center);
    let saved = salvo(&ws);
    let volta = Workspace::from_saved(&saved, |_| true).unwrap();
    assert_eq!(volta.pane_count(), 2);
    assert_eq!(ids(&volta.panes[0]), ids(&ws.panes[0]));
    assert_eq!(ids(&volta.panes[1]), ids(&ws.panes[1]));
    assert_eq!(volta.focused_index(), 1);
}

#[test]
fn aba_com_conversa_que_sumiu_sai_e_a_ativa_passa_para_a_proxima_viva() {
    let ws = com_abas();
    // `b` (a ativa) e `c` sumiram: sobra `a`.
    let volta = Workspace::from_saved(&salvo(&ws), |(_, id)| id == "a").unwrap();
    assert_eq!(ids(&volta.panes[0]), [Some("a".into())]);
    assert_eq!(volta.panes[0].conversation, Some(conv("a")));
    // Só `b` sumiu: a ativa vira a que ficou no lugar dela (`c`).
    let volta = Workspace::from_saved(&salvo(&ws), |(_, id)| id != "b").unwrap();
    assert_eq!(ids(&volta.panes[0]), [Some("a".into()), Some("c".into())]);
    assert_eq!(volta.panes[0].conversation, Some(conv("c")));
    // Nenhuma sobrou: o painel único abre vazio.
    let volta = Workspace::from_saved(&salvo(&ws), |_| false).unwrap();
    assert!(volta.panes[0].conversation.is_none());
}

#[test]
fn config_sem_abas_continua_lendo_e_aba_vazia_nao_e_salva() {
    let toml = "focus = 0\n\n[layout.Split]\nratio = 0.5\n[layout.Split.a]\nLeaf = 0\n[layout.Split.b]\nLeaf = 1\n\n[[painel]]\nprovider = \"claude\"\nid = \"a\"\n\n[[painel]]\nprovider = \"codex\"\nid = \"b\"\n";
    let saved: SavedPanes = toml::from_str(toml).unwrap();
    assert!(saved.panes.iter().all(|p| p.tabs.is_empty()));
    assert!(Workspace::from_saved(&saved, |_| true).is_some());

    let mut ws = com_abas();
    ws.new_tab(0);
    let saved = ws.to_saved();
    assert_eq!(saved.panes[0].tabs.len(), 3, "a aba vazia não entra");
    assert_eq!(
        saved.panes[0].id, "a",
        "sem aba ativa com conversa, vale a primeira"
    );
    assert_eq!(saved.panes[0].active, 0);
}
