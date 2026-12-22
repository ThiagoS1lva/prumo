//! O leitor dentro do app: clique no link, linha certa, busca, copiar e arquivo grande.

use super::*;
use crate::app::PrumoApp;
use crate::config::Config;
use crate::worker::Workers;
use eframe::App as _;
use eframe::egui::{Event, OutputCommand, PointerButton, Pos2, Rect, vec2};

struct Scene {
    ctx: egui::Context,
    app: PrumoApp,
    frame: eframe::Frame,
    dir: PathBuf,
    texts: Vec<(String, Rect)>,
    commands: Vec<OutputCommand>,
}

impl Scene {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("prumo-leitor-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let (workers, _updates) = Workers::with_test_updates();
        let app = PrumoApp::with_workers(&ctx, Config::default(), dir.clone(), workers);
        Self {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            dir,
            texts: Vec::new(),
            commands: Vec::new(),
        }
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn render(&mut self, events: Vec<Event>, link: Option<&str>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| {
            if let Some(link) = link {
                ui.ctx().open_url(egui::OpenUrl::same_tab(link));
            }
            self.app.ui(ui, &mut self.frame);
        });
        out.textures_delta.clear();
        self.commands = out.platform_output.commands;
        self.texts.clear();
        for clipped in &out.shapes {
            collect(&clipped.shape, clipped.clip_rect, &mut self.texts);
        }
    }

    /// Abre `link` (caminho absoluto) e espera a leitura e as cores terminarem.
    fn open(&mut self, link: &str) {
        self.render(vec![], Some(link));
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.app.md_viewer.loading.is_some() {
            assert!(Instant::now() < deadline, "o arquivo não terminou de abrir");
            std::thread::sleep(Duration::from_millis(5));
            self.render(vec![], None);
        }
        self.render(vec![], None);
        self.render(vec![], None);
    }

    fn find(&self, text: &str) -> Option<Rect> {
        self.texts
            .iter()
            .find(|(t, _)| t == text)
            .map(|(_, rect)| *rect)
    }

    fn click(&mut self, text: &str) {
        let pos = self
            .find(text)
            .unwrap_or_else(|| panic!("não está na tela: {text}"))
            .center();
        self.render(vec![Event::PointerMoved(pos)], None);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.render(vec![button(true)], None);
        self.render(vec![button(false)], None);
    }

    fn copied(&self) -> Option<&str> {
        self.commands.iter().find_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Textos desenhados dentro da área visível.
fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, clip, out)),
        egui::Shape::Text(text) => {
            let rect = text.galley.rect.translate(text.pos.to_vec2());
            if clip.intersects(rect) {
                out.push((text.galley.text().to_string(), rect));
            }
        }
        _ => {}
    }
}

fn numbered(lines: usize) -> String {
    (1..=lines)
        .map(|n| format!("INSERT INTO pedidos VALUES ({n}, 'ação');\n"))
        .collect()
}

#[test]
fn sql_abre_na_linha_do_link_com_busca_e_copia() {
    let mut scene = Scene::new("sql");
    let sql = numbered(1000);
    let file = scene.write("001_init.sql", &sql);
    scene.open(&format!("{}:300", file.display()));

    let row = |n: usize| format!("INSERT INTO pedidos VALUES ({n}, 'ação');");
    assert!(
        scene.find(&row(300)).is_some(),
        "a linha 300 não está na tela"
    );
    assert!(scene.find("300").is_some(), "falta o número da linha");
    assert!(scene.find(&row(1)).is_none());
    assert!(
        scene.find("Estilizado").is_none(),
        "o seletor de Markdown não vale para código"
    );
    // Número e texto alinhados na mesma linha.
    let (number, text) = (scene.find("300").unwrap(), scene.find(&row(300)).unwrap());
    assert!((number.center().y - text.center().y).abs() < 3.0);
    assert!(number.right() < text.left());

    scene.click("Copiar");
    assert_eq!(scene.copied(), Some(sql.as_str()));
    scene.render(vec![], None);
    assert!(scene.find("Copiado").is_some());

    scene.click("Buscar no arquivo");
    scene.render(vec![Event::Text("values (77".into())], None);
    scene.render(vec![], None);
    scene.render(vec![], None);
    assert!(scene.find("1/11").is_some(), "77 e 770 a 779");
    assert!(
        scene.find(&row(77)).is_some(),
        "a busca não rolou até a linha"
    );

    // O mesmo arquivo citado em outra linha.
    scene.open(&format!("{}#L900", file.display()));
    assert!(scene.find(&row(900)).is_some());
}

#[test]
fn markdown_continua_com_estilizado_e_puro() {
    let mut scene = Scene::new("md");
    let file = scene.write("LEIA.md", "# Título\n\ntexto do guia\n");
    scene.open(&file.display().to_string());
    assert!(scene.find("Estilizado").is_some());
    assert!(scene.find("texto do guia").is_some());
    assert!(scene.find("Buscar no arquivo").is_none());
    scene.click("Copiar");
    assert_eq!(scene.copied(), Some("# Título\n\ntexto do guia\n"));
}

#[test]
fn arquivo_mudado_recarrega_e_erro_aparece_no_painel() {
    let mut scene = Scene::new("recarga");
    let file = scene.write("a.sql", "SELECT 1;\n");
    scene.open(&file.display().to_string());
    assert!(scene.find("SELECT 1;").is_some());

    scene.write("a.sql", "SELECT 2;\nSELECT 3;\n");
    let viewer = &mut scene.app.md_viewer;
    viewer.last_modified = None;
    viewer.last_check = Instant::now() - REFRESH_INTERVAL * 2;
    let deadline = Instant::now() + Duration::from_secs(30);
    while scene.find("SELECT 3;").is_none() {
        assert!(Instant::now() < deadline, "não recarregou");
        std::thread::sleep(Duration::from_millis(5));
        scene.render(vec![], None);
    }

    let binary = scene.write("b.sql", [1u8, 0, 0, 0, 9, 7, 0, 0]);
    scene.open(&binary.display().to_string());
    assert_eq!(scene.app.md_viewer.error, Some(LoadError::Binary));
    assert!(scene.find("SELECT 3;").is_none());
}

/// Um dump acima do limite abre cortado, avisa e só desenha as linhas da tela.
#[test]
fn dump_grande_abre_cortado_e_leve() {
    let mut scene = Scene::new("dump");
    let file = scene.write("dump.sql", numbered(70_000));
    let start = Instant::now();
    scene.render(vec![], Some(&format!("{}:20000", file.display())));
    while scene.app.md_viewer.content.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
        scene.render(vec![], None);
    }
    let first_text = start.elapsed();
    scene.render(vec![], None);
    assert!(scene.app.md_viewer.truncated);
    assert!(
        scene
            .find("Arquivo grande: mostrando só os primeiros 2 MB.")
            .is_some()
    );
    assert!(scene.find("20000").is_some());
    let rows = scene
        .texts
        .iter()
        .filter(|(t, _)| t.starts_with("INSERT"))
        .count();
    assert!((10..60).contains(&rows), "{rows} linhas desenhadas");

    let start = Instant::now();
    for _ in 0..30 {
        scene.render(vec![], None);
    }
    println!(
        "texto na tela em {first_text:?}; quadro inteiro do app: {:?}",
        start.elapsed() / 30
    );
}

#[test]
fn caminho_da_trilha_relativo_ao_projeto() {
    let root = Path::new("C:/proj");
    assert_eq!(
        trail_path(Some(Path::new("C:/proj/docs/PLANO.md")), Some(root)),
        "docs/PLANO.md"
    );
    assert_eq!(
        trail_path(Some(Path::new("C:/outro/LEIA.md")), Some(root)),
        "C:/outro/LEIA.md"
    );
    assert_eq!(trail_path(None, Some(root)), "");
}
