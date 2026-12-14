//! `ferrum-remote-server --stdio`: serves this machine to one FerrumIDE
//! window over stdin/stdout until stdin closes. Nothing else may write to
//! stdout; diagnostics go to stderr.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--stdio") => {
            let result = ferrum_remote_server::serve(std::io::stdin(), std::io::stdout());
            ferrum_remote_server::term::cleanup();
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("ferrum-remote-server: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("--version") => {
            println!(
                "ferrum-remote-server {} (protocol revision {})",
                env!("CARGO_PKG_VERSION"),
                ferrumeditor_remote_proto::REVISION
            );
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: ferrum-remote-server --stdio | --version");
            ExitCode::from(2)
        }
    }
}
