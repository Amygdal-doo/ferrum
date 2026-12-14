//! The host against `tests/fixtures/guest.wasm` (source in `tests/guest`):
//! denied capabilities are errors, granted ones work, and running out of
//! fuel, time or memory traps without hurting the host.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

use ferrumeditor_core::extensions::capabilities::{Capabilities, WORKTREE_READ, WORKTREE_WRITE};

use super::*;

const GUEST: &[u8] = include_bytes!("../tests/fixtures/guest.wasm");

fn host(limits: Limits) -> Host {
    Host::new(None, limits).expect("host")
}

fn grants(root: &Path, granted: Capabilities) -> Grants {
    let worktree = root.join("project");
    std::fs::create_dir_all(&worktree).expect("mkdir");
    std::fs::write(worktree.join("README.md"), "# Hello\n").expect("write");
    std::fs::write(root.join("secret.txt"), "secret").expect("write");
    Grants {
        extension: "fixture".into(),
        granted,
        worktree: Some(worktree),
        work_dir: root.join("work/fixture"),
        path_env: "/usr/bin:/bin".into(),
    }
}

fn caps(fs: &[&str], network: &[&str], process: &[&str]) -> Capabilities {
    let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    Capabilities {
        fs: set(fs),
        network: set(network),
        process: set(process),
    }
}

fn run(ext: &mut Extension, name: &str, args: &[&str]) -> Result<String, CallError> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    ext.run_command(name, &args)
}

fn denied(result: Result<String, CallError>) -> String {
    match result {
        Err(CallError::Extension(error)) => error,
        other => panic!("expected an error from the extension, got {other:?}"),
    }
}

/// A one-request HTTP server on 127.0.0.1 answering `response`.
fn serve_once(response: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    port
}

#[test]
fn exports_answer_and_messages_are_collected() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut ext = host(Limits::default())
        .load_bytes(GUEST, grants(tmp.path(), Capabilities::default()))
        .expect("loads");
    assert!(!ext.is_running());
    assert_eq!(
        ext.language_server_command("ocean-ls", "/p"),
        Ok(("ocean-ls-bin".into(), vec!["--stdio".into(), "/p".into()]))
    );
    assert!(ext.is_running());
    assert_eq!(
        ext.run_slash_command("explain", "this"),
        Ok("/explain this".into())
    );
    assert_eq!(run(&mut ext, "notify", &["Hi"]), Ok("notified".into()));
    assert_eq!(
        run(&mut ext, "nope", &[]),
        Err(CallError::Extension("unknown command `nope`".into()))
    );
    let messages = ext.take_messages();
    assert_eq!(messages.logs, ["init"]);
    assert_eq!(messages.notifications, ["Hi"]);
    assert_eq!(ext.take_messages(), Messages::default());
    // State lives between calls.
    assert_eq!(run(&mut ext, "count", &[]), Ok("1".into()));
    assert_eq!(run(&mut ext, "count", &[]), Ok("2".into()));
}

#[test]
fn denied_files_network_and_programs_are_errors() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut ext = host(Limits::default())
        .load_bytes(GUEST, grants(tmp.path(), Capabilities::default()))
        .expect("loads");
    assert!(denied(run(&mut ext, "read", &["README.md"])).contains("not allowed"));
    // Refused before connecting: no network is reached.
    let error = denied(run(&mut ext, "http", &["https://example.com/x"]));
    assert!(error.contains("example.com: not allowed"), "{error}");
    let error = denied(run(
        &mut ext,
        "download",
        &["https://example.com/x", "x.bin"],
    ));
    assert!(error.contains("not allowed"), "{error}");
    assert!(denied(run(&mut ext, "spawn", &["sh", "-c", "echo hi"])).contains("not allowed"));
    assert_eq!(run(&mut ext, "which", &["sh"]), Ok("none".into()));
    // WASI: no project folder without `worktree:read`, nothing outside.
    denied(run(&mut ext, "wasi-read", &["README.md"]));
    denied(run(&mut ext, "escape", &[]));
    // The work folder is always there.
    assert_eq!(
        run(&mut ext, "work-write", &["notes.txt", "kept"]),
        Ok("kept".into())
    );
    assert!(tmp.path().join("work/fixture/notes.txt").is_file());
    assert!(ext.is_running(), "denials are errors, not traps");
}

#[test]
fn granted_files_stay_inside_the_project() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = host(Limits::default());
    let mut ext = host
        .load_bytes(GUEST, grants(tmp.path(), caps(&[WORKTREE_READ], &[], &[])))
        .expect("loads");
    assert_eq!(
        run(&mut ext, "read", &["README.md"]),
        Ok("# Hello\n".into())
    );
    assert!(denied(run(&mut ext, "read", &["../secret.txt"])).contains("relative path"));
    #[cfg(unix)]
    {
        let link = ext
            .grants()
            .worktree
            .clone()
            .expect("worktree")
            .join("link");
        std::os::unix::fs::symlink(tmp.path().join("secret.txt"), &link).expect("symlink");
        assert!(denied(run(&mut ext, "read", &["link"])).contains("outside"));
    }
    assert_eq!(
        run(&mut ext, "wasi-read", &["README.md"]),
        Ok("# Hello\n".into())
    );
    denied(run(&mut ext, "wasi-write", &["new.txt"]));

    let mut writer = host
        .load_bytes(GUEST, grants(tmp.path(), caps(&[WORKTREE_WRITE], &[], &[])))
        .expect("loads");
    assert_eq!(
        run(&mut writer, "wasi-write", &["new.txt"]),
        Ok("written".into())
    );
    assert!(tmp.path().join("project/new.txt").is_file());
}

#[cfg(unix)]
#[test]
fn granted_programs_run_in_the_project() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut ext = host(Limits::default())
        .load_bytes(GUEST, grants(tmp.path(), caps(&[], &[], &["sh"])))
        .expect("loads");
    assert_eq!(
        run(
            &mut ext,
            "spawn",
            &["sh", "-c", "ls; echo oops >&2; exit 3"]
        ),
        Ok("3|README.md|oops".into())
    );
    assert!(run(&mut ext, "which", &["sh"]).is_ok_and(|p| p.ends_with("/sh")));
    assert!(denied(run(&mut ext, "spawn", &["ls"])).contains("not allowed"));
}

#[test]
fn granted_hosts_are_reached_and_redirects_checked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut ext = host(Limits::default())
        .load_bytes(GUEST, grants(tmp.path(), caps(&[], &["127.0.0.1"], &[])))
        .expect("loads");
    let port = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
    assert_eq!(
        run(&mut ext, "http", &[&format!("http://127.0.0.1:{port}/x")]),
        Ok("hello".into())
    );
    let port = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata");
    assert_eq!(
        run(
            &mut ext,
            "download",
            &[&format!("http://127.0.0.1:{port}/f"), "bin/tool"]
        ),
        Ok("ok".into())
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("work/fixture/bin/tool")).expect("read"),
        "data"
    );
    assert!(
        denied(run(
            &mut ext,
            "download",
            &["http://127.0.0.1:1/f", "../outside"]
        ))
        .contains("work folder")
    );
    let port = serve_once(
        "HTTP/1.1 302 Found\r\nLocation: http://evil.example/\r\nContent-Length: 0\r\n\r\n",
    );
    let error = denied(run(
        &mut ext,
        "http",
        &[&format!("http://127.0.0.1:{port}/r")],
    ));
    assert!(error.contains("evil.example"), "{error}");
}

#[test]
fn running_out_of_fuel_traps_and_the_next_call_starts_fresh() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let limits = Limits {
        fuel: 50_000_000,
        ..Limits::default()
    };
    let mut ext = host(limits)
        .load_bytes(GUEST, grants(tmp.path(), Capabilities::default()))
        .expect("loads");
    assert_eq!(run(&mut ext, "count", &[]), Ok("1".into()));
    match run(&mut ext, "spin", &[]) {
        Err(CallError::Trap(message)) => assert!(message.contains("fuel"), "{message}"),
        other => panic!("expected a trap, got {other:?}"),
    }
    assert!(!ext.is_running());
    assert_eq!(
        run(&mut ext, "count", &[]),
        Ok("1".into()),
        "a new instance"
    );
    assert_eq!(ext.take_messages().logs, ["init", "init"]);
}

#[test]
fn deadlines_memory_caps_and_panics_trap() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let limits = Limits {
        fuel: u64::MAX,
        deadline: Duration::from_millis(200),
        memory: 64 << 20,
    };
    let mut ext = host(limits)
        .load_bytes(GUEST, grants(tmp.path(), Capabilities::default()))
        .expect("loads");
    match run(&mut ext, "spin", &[]) {
        Err(CallError::Trap(message)) => assert!(message.contains("time limit"), "{message}"),
        other => panic!("expected a trap, got {other:?}"),
    }
    assert!(matches!(
        run(&mut ext, "grow", &[]),
        Err(CallError::Trap(_))
    ));
    assert!(matches!(
        run(&mut ext, "panic", &[]),
        Err(CallError::Trap(_))
    ));
    assert_eq!(run(&mut ext, "count", &[]), Ok("1".into()));
}

#[test]
fn compiled_components_are_cached_and_bad_ones_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache = tmp.path().join("cache");
    let host = Host::new(Some(&cache), Limits::default()).expect("host");
    host.load_bytes(GUEST, grants(tmp.path(), Capabilities::default()))
        .expect("loads");
    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let path = e.path();
                if path.is_dir() { files(&path) } else { 1 }
            })
            .sum()
    }
    assert!(files(&cache) > 1, "cache.toml and a compiled component");
    assert!(
        host.load_bytes(b"not wasm", grants(tmp.path(), Capabilities::default()))
            .is_err()
    );
}
