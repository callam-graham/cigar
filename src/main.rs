mod app;
mod editor;
mod lsp;
mod syntax;
mod text_metrics;
mod theme;
mod ui;

use anyhow::Result;
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--health") {
        println!("{}", lsp::health_report());
        return Ok(());
    }
    let mut app = if let Some(path) = args.first() {
        app::App::new_with_initial_path(Some(PathBuf::from(path)))?
    } else {
        app::App::new()?
    };
    app.run()
}
