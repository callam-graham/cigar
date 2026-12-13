use anyhow::Result;
use cigar_core::{App, askpass_response, lsp};
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Git runs `GIT_ASKPASS` with the prompt as its only argument.
    if std::env::var_os("CIGAR_GIT_ORIGIN").is_some() {
        let prompt = args.first().map(String::as_str).unwrap_or_default();
        let env = |name| std::env::var(name).unwrap_or_default();
        let Some(value) = askpass_response(
            prompt,
            &env("CIGAR_GIT_ORIGIN"),
            &env("CIGAR_GIT_USERNAME"),
            &env("CIGAR_GIT_PASSWORD"),
        ) else {
            eprintln!("cigar: refusing to send credentials to another server: {prompt}");
            std::process::exit(1);
        };
        println!("{value}");
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("cigar {}", env!("CARGO_PKG_VERSION"));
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
