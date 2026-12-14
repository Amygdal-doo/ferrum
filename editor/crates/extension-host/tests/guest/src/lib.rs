//! The extension the host's tests run: each `run-command` name exercises
//! one import or one way to misbehave.

use std::sync::atomic::{AtomicU32, Ordering};

use ferrumeditor_extension_api::{
    Extension, WORK, WORKTREE, export_extension, http, process, ui, worktree,
};

static CALLS: AtomicU32 = AtomicU32::new(0);

struct Fixture;

fn arg(args: &[String], i: usize) -> String {
    args.get(i).cloned().unwrap_or_default()
}

impl Extension for Fixture {
    fn init() -> Result<(), String> {
        ui::log("init");
        Ok(())
    }

    fn language_server_command(
        server_id: String,
        worktree: String,
    ) -> Result<(String, Vec<String>), String> {
        Ok((format!("{server_id}-bin"), vec!["--stdio".into(), worktree]))
    }

    fn run_command(name: String, args: Vec<String>) -> Result<String, String> {
        match name.as_str() {
            "read" => worktree::read_file(&arg(&args, 0)),
            "which" => Ok(worktree::which(&arg(&args, 0)).unwrap_or_else(|| "none".into())),
            "http" => http::http_get(&arg(&args, 0))
                .map(|body| String::from_utf8_lossy(&body).to_string()),
            "download" => http::download_file(&arg(&args, 0), &arg(&args, 1)).map(|()| "ok".into()),
            "spawn" => process::spawn(&arg(&args, 0), args.get(1..).unwrap_or_default())
                .map(|(code, out, err)| format!("{code}|{}|{}", out.trim(), err.trim())),
            "notify" => {
                ui::notify(&arg(&args, 0));
                Ok("notified".into())
            }
            "wasi-read" => std::fs::read_to_string(format!("{WORKTREE}/{}", arg(&args, 0)))
                .map_err(|e| e.to_string()),
            "wasi-write" => std::fs::write(format!("{WORKTREE}/{}", arg(&args, 0)), "x")
                .map(|()| "written".into())
                .map_err(|e| e.to_string()),
            "work-write" => {
                let path = format!("{WORK}/{}", arg(&args, 0));
                std::fs::write(&path, arg(&args, 1)).map_err(|e| e.to_string())?;
                std::fs::read_to_string(&path).map_err(|e| e.to_string())
            }
            "escape" => std::fs::read_to_string("/etc/hosts").map_err(|e| e.to_string()),
            "count" => Ok((CALLS.fetch_add(1, Ordering::SeqCst) + 1).to_string()),
            "spin" => {
                let mut n: u64 = 0;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "grow" => {
                let mut blocks: Vec<Vec<u8>> = Vec::new();
                loop {
                    blocks.push(vec![1; 16 << 20]);
                    std::hint::black_box(&blocks);
                }
            }
            "panic" => panic!("asked to panic"),
            other => Err(format!("unknown command `{other}`")),
        }
    }

    fn run_slash_command(name: String, args: String) -> Result<String, String> {
        Ok(format!("/{name} {args}"))
    }
}

export_extension!(Fixture);
