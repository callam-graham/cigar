mod app;
mod lsp;
mod syntax;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
    let mut app = app::App::new()?;
    app.run()
}
