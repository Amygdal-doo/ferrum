//! `ferrum-assoc [--check]`: writes the packaging fragments generated
//! from the associations table into the repository (see
//! `ferrum_defaults::packaging`); with `--check`, only reports stale ones.

use std::path::{Path, PathBuf};

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut stale = Vec::new();
    for (relative, contents) in ferrum_defaults::packaging::fragments() {
        let path: PathBuf = root.join(&relative);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(contents.as_str()) {
            continue;
        }
        stale.push(relative.clone());
        if !check {
            if let Some(parent) = path.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                eprintln!("ferrum-assoc: {}: {e}", parent.display());
                std::process::exit(1);
            }
            if let Err(e) = std::fs::write(&path, contents) {
                eprintln!("ferrum-assoc: {relative}: {e}");
                std::process::exit(1);
            }
            println!("wrote {relative}");
        }
    }
    if check && !stale.is_empty() {
        eprintln!(
            "stale (run `cargo run -p ferrum-defaults --bin ferrum-assoc`): {}",
            stale.join(", ")
        );
        std::process::exit(1);
    }
}
