//! Agentes primários da pasta ou da sessão ACP já aberta.
use crate::app::{Action, PrumoApp};
use eframe::egui;

fn return_agent<'a>(agents: &'a [(String, String)], previous: Option<&str>) -> Option<&'a str> {
    let mut choices = agents
        .iter()
        .map(|(id, _)| id.as_str())
        .filter(|id| *id != "plan");
    choices
        .clone()
        .find(|id| Some(*id) == previous)
        .or_else(|| choices.clone().find(|id| *id == "build"))
        .or_else(|| choices.next())
}

impl PrumoApp {
    pub(super) fn opencode_agent_picker(&mut self, ui: &mut egui::Ui, id: &str, mode: &str) {
        let lang = self.config.language;
        let (catalog, loading) = self.opencode_catalog(ui.ctx(), id);
        let chat = self.chats.get(id);
        let agents = chat
            .map(|c| c.agents())
            .filter(|a| !a.is_empty())
            .or_else(|| catalog.as_ref().map(|c| c.agents.as_slice()))
            .unwrap_or_default();
        let agent = lang.t("Agente", "Agent");
        let label = agents
            .iter()
            .find(|(key, _)| key == mode)
            .map(|(_, name)| name.as_str())
            .unwrap_or(if mode.is_empty() { agent } else { mode });
        let wide = ui.available_width() > 390.;
        let previous = chat.and_then(|c| c.previous_agent.as_deref());
        let back = return_agent(agents, previous);
        let toggle = agents.iter().any(|(k, _)| k == "plan") && back.is_some();
        let plan = lang.t("Planejar", "Plan");
        let mut chosen = None;
        let mut planning = mode == "plan";
        ui.add_enabled_ui(!agents.is_empty(), |ui| {
            egui::ComboBox::from_id_salt(("oc_agent", id))
                .width(if wide { 98. } else { 72. })
                .truncate()
                .selected_text(label)
                .show_ui(ui, |ui| {
                    if toggle && !wide && ui.checkbox(&mut planning, plan).changed() {
                        chosen = if planning { Some("plan") } else { back };
                        ui.close();
                    }
                    for (key, name) in agents {
                        if ui
                            .selectable_label(key == mode, name)
                            .on_hover_text(key)
                            .clicked()
                        {
                            chosen = Some(key.as_str());
                        }
                    }
                })
                .response
                .on_hover_text(if agents.is_empty() {
                    crate::i18n::chat::catalog_status(lang, loading)
                } else {
                    label
                });
        });
        if toggle && wide && ui.checkbox(&mut planning, plan).changed() {
            chosen = if planning { Some("plan") } else { back };
        }
        if let Some(value) = chosen
            && value != mode
        {
            self.actions
                .push(Action::SetChatMode(id.into(), value.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn opencode_planejar_restaura_apenas_agente_disponivel() {
        let agents = ["build", "plan", "revisor"].map(|s| (s.to_owned(), s.to_owned()));
        assert_eq!(
            super::return_agent(&agents, Some("revisor")),
            Some("revisor")
        );
        assert_eq!(
            super::return_agent(&agents, Some("removido")),
            Some("build")
        );
        assert_eq!(super::return_agent(&agents[1..2], None), None);
    }
}
