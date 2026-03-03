mod app;
mod editor;
mod lsp;
mod syntax;
mod theme;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
    if std::env::args().skip(1).any(|arg| arg == "--health") {
        println!("{}", lsp::health_report());
        return Ok(());
    }
    let mut app = app::App::new()?;
    app.run()
}
