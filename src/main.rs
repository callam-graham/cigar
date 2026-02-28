mod app;
mod editor;
mod lsp;
mod syntax;
mod theme;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
    let mut app = app::App::new()?;
    app.run()
}
