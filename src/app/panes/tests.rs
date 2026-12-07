use super::*;

fn conv(id: &str) -> Conversation {
    (Provider::Claude, id.to_string())
}

fn area() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(1000.0, 600.0))
}

fn sem_arrasto(_: egui::Id, _: egui::Rect) -> f32 {
    0.0
}

#[test]
fn workspace_comeca_com_um_painel_em_foco_sem_conversa() {
    let ws = Workspace::default();
    assert_eq!(ws.pane_count(), 1);
    assert!(ws.focused().conversation.is_none());
    assert!(ws.focused().transcript.is_none());
    assert!(ws.focused().transcript_rect.is_none());
}

#[test]
fn clear_rects_zera_a_area_de_todos_os_paineis() {
    let mut ws = Workspace::default();
    ws.open_beside(conv("b"));
    for pane in ws.panes_mut() {
        pane.transcript_rect = Some(area());
    }
    ws.clear_rects();
    assert!(ws.panes().iter().all(|p| p.transcript_rect.is_none()));
}

#[test]
fn um_painel_ocupa_a_area_inteira() {
    let mut ws = Workspace::default();
    let rects = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    assert_eq!(rects, vec![(0, area())]);
}

#[test]
fn abrir_ao_lado_cria_o_segundo_painel_a_direita_e_da_o_foco() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    let idx = ws.open_beside(conv("b"));
    assert_eq!(idx, 1);
    assert_eq!(ws.pane_count(), 2);
    assert_eq!(ws.focused_index(), 1);
    let rects = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    assert_eq!(rects.len(), 2);
    let (i0, r0) = rects[0];
    let (i1, r1) = rects[1];
    assert_eq!((i0, i1), (0, 1));
    assert!(r0.right() <= r1.left(), "o primeiro fica à esquerda");
    assert_eq!(r0.left(), area().left());
    assert_eq!(r1.right(), area().right());
    assert!((r1.left() - r0.right() - DIVIDER).abs() < 0.01);
    assert_eq!(ws.panes()[0].conversation, Some(conv("a")));
    assert_eq!(ws.panes()[1].conversation, Some(conv("b")));
}

#[test]
fn conversa_ja_aberta_so_recebe_o_foco() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    assert_eq!(ws.open_beside(conv("a")), 0);
    assert_eq!(ws.focused_index(), 0);
    assert_eq!(ws.pane_count(), 2);
}

#[test]
fn no_maximo_de_paineis_ocupa_o_que_nao_esta_em_foco() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    ws.set_focus(0);
    let idx = ws.open_beside(conv("c"));
    assert_eq!(idx, 1);
    assert_eq!(ws.pane_count(), MAX_PANES);
    assert_eq!(ws.panes()[0].conversation, Some(conv("a")));
    assert_eq!(ws.panes()[1].conversation, Some(conv("c")));
    assert_eq!(ws.focused_index(), 1);
}

#[test]
fn fechar_um_painel_devolve_a_area_ao_que_sobrou() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    assert!(ws.close(0));
    assert_eq!(ws.pane_count(), 1);
    assert_eq!(ws.focused_index(), 0);
    assert_eq!(ws.focused().conversation, Some(conv("b")));
    let rects = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    assert_eq!(rects, vec![(0, area())]);
}

#[test]
fn fechar_o_painel_em_foco_passa_o_foco_ao_vizinho() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    assert_eq!(ws.focused_index(), 1);
    assert!(ws.close(1));
    assert_eq!(ws.focused_index(), 0);
    assert_eq!(ws.focused().conversation, Some(conv("a")));
}

#[test]
fn o_ultimo_painel_nao_fecha() {
    let mut ws = Workspace::default();
    assert!(!ws.close(0));
    assert_eq!(ws.pane_count(), 1);
}

#[test]
fn arrastar_o_divisor_muda_a_proporcao_e_respeita_o_minimo() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    let id = egui::Id::unique("t");
    let r = ws.arrange(area(), id, &mut |_, _| 100.0);
    let esquerda = r[0].1.width();
    assert!((esquerda - (496.0 + 100.0)).abs() < 0.01, "{esquerda}");
    // Um arrasto enorme para a direita para no mínimo do painel da direita.
    let r = ws.arrange(area(), id, &mut |_, _| 100_000.0);
    assert!((r[1].1.width() - MIN_PANE_WIDTH).abs() < 0.01);
    // E para a esquerda, no mínimo do painel da esquerda.
    let r = ws.arrange(area(), id, &mut |_, _| -100_000.0);
    assert!((r[0].1.width() - MIN_PANE_WIDTH).abs() < 0.01);
}

#[test]
fn janela_estreita_divide_o_espaco_por_igual() {
    let estreita = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0));
    let s = split_rects(estreita, 0.9, MIN_PANE_WIDTH);
    assert!((s.a.width() - s.b.width()).abs() < 0.01);
    assert!((s.a.width() + DIVIDER + s.b.width() - 500.0).abs() < 0.01);
}

#[test]
fn renomear_e_apagar_conversas_valem_para_todos_os_paineis() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_beside(conv("b"));
    ws.rename_conversation(&conv("b"), conv("b2"));
    assert_eq!(ws.panes()[1].conversation, Some(conv("b2")));
    ws.drop_conversations(|(_, id)| id == "a");
    assert!(ws.panes()[0].conversation.is_none());
    assert_eq!(ws.panes()[1].conversation, Some(conv("b2")));
}

impl Workspace {
    fn set_selected_for_test(&mut self, c: Conversation) {
        self.focused_mut().conversation = Some(c);
    }
}

fn retangulo() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1000.0, 600.0))
}

#[test]
fn zonas_de_soltura_dividem_nos_tercos_e_substituem_no_meio() {
    let r = retangulo();
    let y = r.center().y;
    assert_eq!(drop_zone(r, egui::pos2(110.0, y), true), DropZone::Left);
    assert_eq!(
        drop_zone(r, egui::pos2(r.center().x, y), true),
        DropZone::Center
    );
    assert_eq!(drop_zone(r, egui::pos2(1090.0, y), true), DropZone::Right);
    // Sem espaço para dividir, o painel inteiro substitui.
    assert_eq!(drop_zone(r, egui::pos2(110.0, y), false), DropZone::Center);
    assert_eq!(drop_zone(r, egui::pos2(1090.0, y), false), DropZone::Center);
}

#[test]
fn realce_da_zona_cobre_a_metade_onde_a_conversa_vai_ficar() {
    let r = retangulo();
    let esq = zone_rect(r, DropZone::Left);
    let dir = zone_rect(r, DropZone::Right);
    assert_eq!((esq.left(), esq.width()), (r.left(), 500.0));
    assert_eq!((dir.right(), dir.width()), (r.right(), 500.0));
    assert_eq!(zone_rect(r, DropZone::Center), r);
}

#[test]
fn soltar_a_esquerda_abre_o_painel_novo_antes_do_atual() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    let idx = ws.place(conv("b"), 0, DropZone::Left);
    assert_eq!((idx, ws.pane_count(), ws.focused_index()), (1, 2, 1));
    let rects = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    let dono = |i: usize| rects.iter().find(|(p, _)| *p == i).unwrap().1;
    assert!(dono(1).right() <= dono(0).left(), "b fica à esquerda de a");
    assert_eq!(ws.panes()[1].conversation, Some(conv("b")));
}

#[test]
fn soltar_a_direita_abre_o_painel_novo_depois_do_atual() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.place(conv("b"), 0, DropZone::Right);
    let rects = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    let dono = |i: usize| rects.iter().find(|(p, _)| *p == i).unwrap().1;
    assert!(dono(0).right() <= dono(1).left());
}

#[test]
fn soltar_no_meio_ou_sem_espaco_substitui_a_conversa_do_painel() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.place(conv("b"), 0, DropZone::Center);
    assert_eq!(ws.pane_count(), 1);
    assert_eq!(ws.focused().conversation, Some(conv("b")));

    // No máximo de painéis, soltar nas bordas também substitui o painel alvo.
    ws.place(conv("c"), 0, DropZone::Right);
    assert_eq!(ws.pane_count(), 2);
    ws.place(conv("d"), 0, DropZone::Left);
    assert_eq!(ws.pane_count(), MAX_PANES);
    assert_eq!(ws.panes()[0].conversation, Some(conv("d")));
    assert_eq!(ws.panes()[1].conversation, Some(conv("c")));
    assert_eq!(ws.focused_index(), 0);
}

#[test]
fn soltar_conversa_ja_aberta_so_da_o_foco() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.place(conv("b"), 0, DropZone::Right);
    assert_eq!(ws.place(conv("a"), 1, DropZone::Left), 0);
    assert_eq!(ws.pane_count(), 2);
    assert_eq!(ws.focused_index(), 0);
    assert_eq!(ws.panes()[1].conversation, Some(conv("b")));
}

#[test]
fn conversa_nova_ao_lado_abre_painel_vazio_e_no_maximo_esvazia_o_outro() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    let novo = ws.open_empty_beside();
    assert_eq!((novo, ws.pane_count(), ws.focused_index()), (1, 2, 1));
    assert!(ws.focused().conversation.is_none());
    assert_eq!(ws.panes()[0].conversation, Some(conv("a")));

    ws.set_focus(0);
    let outro = ws.open_empty_beside();
    assert_eq!(outro, 1);
    assert_eq!(ws.pane_count(), 2);
    assert_eq!(ws.panes()[0].conversation, Some(conv("a")));
}

fn dois_paineis() -> Workspace {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.place(conv("b"), 0, DropZone::Right);
    ws
}

fn saved_de(ws: &Workspace) -> SavedPanes {
    ws.to_saved()
}

#[test]
fn salvar_e_restaurar_devolve_os_mesmos_paineis_foco_e_proporcao() {
    let mut ws = dois_paineis();
    // Arrasta o divisor para guardar uma proporção diferente de 0,5.
    ws.arrange(area(), egui::Id::unique("t"), &mut |_, _| 100.0);
    ws.set_focus(0);
    let saved = saved_de(&ws);
    assert_eq!(saved.panes.len(), 2);
    assert_eq!(saved.focus, 0);

    let mut volta = Workspace::from_saved(&saved, |_| true).expect("restaura");
    assert_eq!(volta.pane_count(), 2);
    assert_eq!(volta.focused_index(), 0);
    assert_eq!(volta.panes()[0].conversation, Some(conv("a")));
    assert_eq!(volta.panes()[1].conversation, Some(conv("b")));
    let antes = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    let depois = volta.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    assert_eq!(antes, depois, "a proporção do divisor se perdeu");
}

#[test]
fn com_menos_de_dois_paineis_nada_e_salvo_nem_restaurado() {
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    assert_eq!(saved_de(&ws), SavedPanes::default());
    assert!(Workspace::from_saved(&SavedPanes::default(), |_| true).is_none());

    // Um painel vazio ao lado de um cheio também conta como um só.
    let mut ws = Workspace::default();
    ws.set_selected_for_test(conv("a"));
    ws.open_empty_beside();
    assert_eq!(ws.pane_count(), 2);
    assert_eq!(saved_de(&ws), SavedPanes::default());
}

#[test]
fn conversa_que_sumiu_some_do_painel_e_a_divisao_se_recolhe() {
    let ws = dois_paineis();
    let saved = saved_de(&ws);
    let volta = Workspace::from_saved(&saved, |(_, id)| id != "a").expect("restaura");
    assert_eq!(volta.pane_count(), 1);
    assert_eq!(volta.focused().conversation, Some(conv("b")));
    // Se nenhuma existe mais, sobra um painel vazio.
    let vazio = Workspace::from_saved(&saved, |_| false).expect("restaura");
    assert_eq!(vazio.pane_count(), 1);
    assert!(vazio.focused().conversation.is_none());
}

#[test]
fn layout_inconsistente_abre_com_um_painel_so() {
    let mut saved = saved_de(&dois_paineis());
    saved.layout = Some(Layout::Leaf(0));
    assert!(
        Workspace::from_saved(&saved, |_| true).is_none(),
        "folhas a menos"
    );
    saved.layout = Some(Layout::Split {
        ratio: 0.5,
        a: Box::new(Layout::Leaf(0)),
        b: Box::new(Layout::Leaf(5)),
    });
    assert!(
        Workspace::from_saved(&saved, |_| true).is_none(),
        "índice fora"
    );
    saved.layout = None;
    assert!(
        Workspace::from_saved(&saved, |_| true).is_none(),
        "sem layout"
    );
}

#[test]
fn proporcao_invalida_do_config_volta_ao_meio_e_foco_fora_do_intervalo_e_ajustado() {
    let mut saved = saved_de(&dois_paineis());
    saved.focus = 99;
    saved.layout = Some(Layout::Split {
        ratio: f32::NAN,
        a: Box::new(Layout::Leaf(0)),
        b: Box::new(Layout::Leaf(1)),
    });
    let mut ws = Workspace::from_saved(&saved, |_| true).expect("restaura");
    assert_eq!(ws.focused_index(), 1);
    let r = ws.arrange(area(), egui::Id::unique("t"), &mut sem_arrasto);
    assert!(r[0].1.width().is_finite());
    assert!((r[0].1.width() - r[1].1.width()).abs() < 0.01);
}

#[test]
fn foco_salvo_acompanha_o_indice_depois_de_tirar_painel_vazio() {
    // Três painéis salvos à mão (o limite de hoje é 2, mas o formato já aceita mais).
    let saved = SavedPanes {
        focus: 2,
        layout: Some(Layout::Split {
            ratio: 0.4,
            a: Box::new(Layout::Leaf(0)),
            b: Box::new(Layout::Split {
                ratio: 0.5,
                a: Box::new(Layout::Leaf(1)),
                b: Box::new(Layout::Leaf(2)),
            }),
        }),
        panes: ["a", "b", "c"]
            .map(|id| saved::SavedPane {
                provider: Provider::Claude,
                id: id.into(),
            })
            .to_vec(),
    };
    let ws = Workspace::from_saved(&saved, |(_, id)| id != "b").expect("restaura");
    assert_eq!(ws.pane_count(), 2);
    assert_eq!(ws.focused().conversation, Some(conv("c")));
    assert_eq!(saved_de(&ws).panes.len(), 2);
}
