//! The behaviour every [`Host`] must match, checked against a scratch
//! folder on that host. `LocalHost` defines it; a remote host runs the
//! same checks over its transport. Fixtures are made through the host
//! itself, so the scratch folder may be on another machine.
//!
//! `Fs::trash` is not checked: on this machine it would fill the user's
//! real Trash.

use std::collections::HashMap;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::{FindError, Host, ProcessSpec, SearchLimits, SearchQuery, StdioMode};

/// Runs every check. `scratch` is an empty folder on the host. Panics on
/// the first mismatch.
pub fn run_conformance(host: &dyn Host, scratch: &Path) {
    check_files(host, &scratch.join("files"));
    check_tree_ops(host, &scratch.join("tree"));
    check_list_files(host, &scratch.join("list"));
    check_search(host, &scratch.join("search"));
    check_processes(host, &scratch.join("proc"));
    check_watch(host, &scratch.join("watch"));
}

fn write(host: &dyn Host, path: &Path, text: &str) {
    if let Some(parent) = path.parent()
        && !host.fs().exists(parent)
    {
        host.fs().create_dir(parent).expect("create parent");
    }
    host.fs()
        .write_atomic(path, text.as_bytes())
        .expect("write fixture");
}

pub fn check_files(host: &dyn Host, dir: &Path) {
    let fs = host.fs();
    fs.create_dir(dir).expect("create dir");
    let path = dir.join("f.txt");
    fs.write_atomic(&path, b"one\r\ntwo").expect("write");
    assert_eq!(fs.read(&path).expect("read"), b"one\r\ntwo");
    fs.write_atomic(&path, b"three").expect("overwrite");
    assert_eq!(fs.read_to_string(&path).expect("read"), "three");
    let metadata = fs.metadata(&path).expect("metadata");
    assert!(metadata.is_file && !metadata.is_dir);
    assert_eq!(metadata.len, 5);
    assert_eq!(fs.stamp(&path).expect("stamp").len, 5);
    assert!(fs.is_dir(dir) && fs.is_file(&path) && fs.exists(&path));
    // The temporary file is gone.
    assert_eq!(fs.read_dir(dir).expect("read_dir").len(), 1);

    let missing = dir.join("missing.txt");
    assert!(!fs.exists(&missing));
    let kind = |r: io::Result<Vec<u8>>| r.err().map(|e| e.kind());
    assert_eq!(kind(fs.read(&missing)), Some(io::ErrorKind::NotFound));
    assert_eq!(
        fs.metadata(&missing).err().map(|e| e.kind()),
        Some(io::ErrorKind::NotFound)
    );
    fs.write_atomic(&dir.join("bad.txt"), &[0xff, 0xfe])
        .expect("write");
    assert!(fs.read_to_string(&dir.join("bad.txt")).is_err());
}

pub fn check_tree_ops(host: &dyn Host, dir: &Path) {
    let fs = host.fs();
    let file = dir.join("x/y/new.txt");
    fs.create_file(&file).expect("create file with parents");
    assert!(fs.is_file(&file));
    assert_eq!(
        fs.create_file(&file).err().map(|e| e.kind()),
        Some(io::ErrorKind::AlreadyExists)
    );
    let folder = dir.join("made");
    fs.create_dir(&folder).expect("mkdir");
    assert!(fs.create_dir(&folder).is_err());

    let mut entries = fs.read_dir(dir).expect("read_dir");
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let listed: Vec<(&str, bool)> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir))
        .collect();
    assert_eq!(listed, vec![("made", true), ("x", true)]);
    assert_eq!(entries[0].path, folder);

    let renamed = dir.join("moved/made2");
    fs.rename(&folder, &renamed)
        .expect("rename into a new folder");
    assert!(fs.is_dir(&renamed) && !fs.exists(&folder));
    assert_eq!(
        fs.rename(&renamed, &dir.join("x")).err().map(|e| e.kind()),
        Some(io::ErrorKind::AlreadyExists)
    );

    let canonical = fs
        .canonicalize(&dir.join("x/y/../y/new.txt"))
        .expect("canonicalize");
    assert_eq!(canonical, fs.canonicalize(&file).expect("canonicalize"));
}

pub fn check_list_files(host: &dyn Host, root: &Path) {
    for (path, text) in [
        (".gitignore", "target/\n"),
        (".git/config", ""),
        (".env", ""),
        (".DS_Store", ""),
        ("b.txt", ""),
        ("src/nested/deep.rs", ""),
        ("target/junk", ""),
    ] {
        write(host, &root.join(path), text);
    }
    let files: Vec<String> = host
        .fs()
        .list_files(root, 100)
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        files,
        vec![".env", ".gitignore", "b.txt", "src/nested/deep.rs"]
    );
    assert_eq!(host.fs().list_files(root, 2).len(), 2);
}

pub fn check_search(host: &dyn Host, root: &Path) {
    write(host, &root.join(".gitignore"), "target/\n");
    write(
        host,
        &root.join("src/a.rs"),
        "fn main() {\n    let needle = 1;\n}\n",
    );
    write(
        host,
        &root.join("src/b.rs"),
        "needle needle\nnothing\nNEEDLE\n",
    );
    write(host, &root.join("target/out.rs"), "needle\n");
    let fs = host.fs();
    let none = HashMap::new();
    let run = |query: &SearchQuery, limits: &SearchLimits, cancel: bool| {
        fs.search(
            root,
            query,
            limits,
            &AtomicBool::new(cancel),
            &|_| true,
            &none,
        )
    };
    let needle = SearchQuery::plain("needle");
    let result = run(&needle, &SearchLimits::default(), false).expect("search");
    let names: Vec<PathBuf> = result
        .files
        .iter()
        .map(|f| f.path.strip_prefix(root).expect("prefix").to_path_buf())
        .collect();
    assert_eq!(
        names,
        vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
    );
    assert_eq!(result.total_matches, 4);
    assert_eq!(result.files[0].matches[0].line, 1);
    assert_eq!(result.files[0].matches[0].byte_range, 8..14);
    assert_eq!(result.files[0].matches[0].line_text, "    let needle = 1;");

    let limits = SearchLimits {
        max_results: 2,
        ..SearchLimits::default()
    };
    assert!(run(&needle, &limits, false).expect("search").truncated);
    assert!(
        run(&needle, &SearchLimits::default(), true)
            .expect("search")
            .cancelled
    );
    assert!(matches!(
        run(
            &SearchQuery::plain("(").regex(true),
            &SearchLimits::default(),
            false
        ),
        Err(FindError::InvalidRegex(_))
    ));

    let buffers = HashMap::from([(root.join("src/a.rs"), "needle\nneedle\n".to_string())]);
    let masked = fs
        .search(
            root,
            &needle,
            &SearchLimits::default(),
            &AtomicBool::new(false),
            &|rel| rel.ends_with("a.rs"),
            &buffers,
        )
        .expect("search");
    assert_eq!(masked.files.len(), 1);
    let lines: Vec<usize> = masked.files[0].matches.iter().map(|m| m.line).collect();
    assert_eq!(lines, vec![0, 1]);
}

pub fn check_processes(host: &dyn Host, dir: &Path) {
    host.fs().create_dir(dir).expect("mkdir");
    let sh = |script: &str| ProcessSpec::new("/bin/sh").args(["-c", script]);

    let mut process = host.spawn(&sh("cat; echo err >&2; exit 3")).expect("spawn");
    let mut stdin = process.take_stdin().expect("stdin");
    stdin.write_all(b"hello").expect("write stdin");
    drop(stdin);
    let mut stdout = String::new();
    process
        .take_stdout()
        .expect("stdout")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    let mut stderr = String::new();
    process
        .take_stderr()
        .expect("stderr")
        .read_to_string(&mut stderr)
        .expect("read stderr");
    assert_eq!((stdout.as_str(), stderr.as_str()), ("hello", "err\n"));
    let status = process.wait().expect("wait");
    assert_eq!(status.code, Some(3));
    assert!(!status.success());
    assert!(process.take_stdout().is_none());

    let output = host
        .output(
            &sh("pwd; printf %s \"$FERRUM_CONFORMANCE\"")
                .cwd(dir)
                .env("FERRUM_CONFORMANCE", "yes")
                .stderr(StdioMode::Null),
        )
        .expect("output");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let (pwd, env) = text.split_once('\n').expect("two lines");
    assert_eq!(
        host.fs()
            .canonicalize(Path::new(pwd))
            .expect("canonical pwd"),
        host.fs().canonicalize(dir).expect("canonical dir")
    );
    assert_eq!(env, "yes");

    let mut sleeper = host
        .spawn(&sh("sleep 30").stdin(StdioMode::Null))
        .expect("spawn sleep");
    let started = Instant::now();
    sleeper.kill().expect("kill");
    assert!(!sleeper.wait().expect("wait").success());
    assert!(started.elapsed() < Duration::from_secs(10));

    assert!(
        host.spawn(&ProcessSpec::new(dir.join("no-such-program")))
            .is_err()
    );
}

pub fn check_watch(host: &dyn Host, dir: &Path) {
    let fs = host.fs();
    fs.create_dir(dir).expect("mkdir");
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    let watch = fs
        .watch(
            dir,
            true,
            Box::new(move |paths| {
                tx.send(paths).ok();
            }),
        )
        .expect("watch");
    // Some backends start late: keep writing until an event names the file.
    let target = dir.join("changed.txt");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = false;
    while !seen && Instant::now() < deadline {
        fs.write_atomic(&target, b"x").expect("write");
        while let Ok(paths) = rx.recv_timeout(Duration::from_millis(250)) {
            if paths.iter().any(|p| p.file_name() == target.file_name()) {
                seen = true;
                break;
            }
        }
    }
    assert!(seen, "no change event for {}", target.display());
    drop(watch);
}
