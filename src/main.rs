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
    if args.first().is_some_and(|arg| arg == "--git-askpass") {
        let prompt = args.get(1).map(String::as_str).unwrap_or_default();
        let value = if prompt.to_ascii_lowercase().contains("username") {
            std::env::var("CIGAR_GIT_USERNAME").unwrap_or_default()
        } else {
            std::env::var("CIGAR_GIT_PASSWORD").unwrap_or_default()
        };
        println!("{value}");
        return Ok(());
    }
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
