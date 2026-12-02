//! Embute o ícone e os metadados no `.exe` do Windows (Explorer, barra de tarefas, instalador).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Prumo")
            .set("FileDescription", "Prumo");
        res.compile()
            .expect("falha ao embutir o ícone no executável");
    }
}
