use anyhow::Result;
use cigar_core::{App, lsp};
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("cigar {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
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
        App::new_with_initial_path(Some(PathBuf::from(path)))?
    } else {
        App::new()?
    };
    app.run()
}

fn print_help() {
    println!(
        "cigar {}\nA terminal text editor\n\nUSAGE:\n    cigar [OPTIONS] [PATH]\n\nOPTIONS:\n    -h, --help       Print help information\n    -V, --version    Print version information\n        --health     Print LSP server health information",
        env!("CARGO_PKG_VERSION")
    );
}
