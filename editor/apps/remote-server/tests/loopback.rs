//! `RemoteHost` against this server on the same machine: the host
//! conformance suite, process kill, a dropped connection, reconnecting and
//! the handshake.

use std::io::{self, BufRead as _, BufReader, Read as _};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ferrumeditor_host::conformance::run_conformance;
use ferrumeditor_host::{Host, HostId, ProcessSpec, StdioMode, TerminalEndpoint};
use ferrumeditor_remote::{Loopback, RemoteHost};
use ferrumeditor_remote_proto::{
    CONTROL, ClientMsg, Hello, REVISION, ServerMsg, decode_control, encode_control, read_frame,
    write_frame,
};

fn binary() -> RemoteHost {
    RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::binary(env!("CARGO_BIN_EXE_ferrum-remote-server")),
    )
    .expect("connect")
}

fn in_process() -> RemoteHost {
    RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::in_process(|reader, writer| {
            ferrum_remote_server::serve(reader, writer).ok();
        }),
    )
    .expect("connect")
}

fn sh(script: &str) -> ProcessSpec {
    ProcessSpec::new("/bin/sh").args(["-c", script])
}

#[test]
fn remote_host_conforms_in_process() {
    let dir = tempfile::tempdir().expect("tempdir");
    run_conformance(&in_process(), dir.path());
}

#[test]
fn remote_host_conforms_over_the_server_binary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = binary();
    run_conformance(&host, dir.path());
    assert_eq!(host.id(), HostId::Ssh("loopback".into()));
    assert!(matches!(
        host.terminal_endpoint(),
        TerminalEndpoint::Remote(c) if c.label() == "ssh:loopback"
    ));
    let server = host.server().expect("hello");
    assert_eq!(server.revision, REVISION);
    assert_eq!(server.os, std::env::consts::OS);
}

#[test]
fn kill_ends_a_running_process_and_its_output() {
    let host = in_process();
    let mut process = host
        .spawn(&sh("echo started; exec sleep 30").stdin(StdioMode::Null))
        .expect("spawn");
    let mut stdout = BufReader::new(process.take_stdout().expect("stdout"));
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read");
    assert_eq!(line, "started\n");
    let started = Instant::now();
    process.kill().expect("kill");
    let status = process.wait().expect("wait");
    assert_eq!(status.code, None, "ended by a signal");
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).expect("output ends");
    assert!(rest.is_empty());
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn search_mask_is_applied_on_the_client() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = in_process();
    let fs = host.fs();
    for name in ["a.rs", "b.md", "c.rs"] {
        fs.write_atomic(&dir.path().join(name), b"needle\n")
            .expect("write");
    }
    let result = fs
        .search(
            dir.path(),
            &ferrumeditor_host::SearchQuery::plain("needle"),
            &Default::default(),
            &Default::default(),
            &|rel| rel.extension().is_some_and(|e| e == "rs"),
            &Default::default(),
        )
        .expect("search");
    let names: Vec<PathBuf> = result
        .files
        .iter()
        .map(|f| {
            f.path
                .strip_prefix(dir.path())
                .expect("prefix")
                .to_path_buf()
        })
        .collect();
    assert_eq!(names, vec![PathBuf::from("a.rs"), PathBuf::from("c.rs")]);
    assert_eq!(result.files_searched, 2);
}

/// Waits for a change event naming `name`, writing the file until one comes.
fn sees_change(
    host: &RemoteHost,
    rx: &mpsc::Receiver<Vec<PathBuf>>,
    file: &std::path::Path,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        host.fs().write_atomic(file, b"x").expect("write");
        while let Ok(paths) = rx.recv_timeout(Duration::from_millis(250)) {
            if paths.iter().any(|p| p.file_name() == file.file_name()) {
                return true;
            }
        }
    }
    false
}

#[test]
fn a_dropped_connection_fails_calls_in_flight_and_reconnect_restores_watches() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = binary();
    let (tx, rx) = mpsc::channel();
    let _watch = host
        .fs()
        .watch(
            dir.path(),
            true,
            Box::new(move |paths| {
                tx.send(paths).ok();
            }),
        )
        .expect("watch");
    assert!(sees_change(&host, &rx, &dir.path().join("before.txt")));

    // A process whose output and exit are awaited when the server dies.
    let mut sleeper = host
        .spawn(&sh("echo up; exec sleep 5").stdin(StdioMode::Null))
        .expect("spawn");
    let mut stdout = BufReader::new(sleeper.take_stdout().expect("stdout"));
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read");
    let waiting = std::thread::spawn(move || sleeper.wait());

    // The server's child kills the server: `$PPID` is the server.
    let killed = host.output(&sh("kill -9 $PPID; sleep 5"));
    assert!(killed.is_err(), "the call in flight fails");
    let started = Instant::now();
    let waited = waiting.join().expect("join");
    assert!(waited.is_err(), "wait in flight fails: {waited:?}");
    let mut rest = Vec::new();
    let read = stdout.read_to_end(&mut rest);
    assert_eq!(
        read.err().map(|e| e.kind()),
        Some(io::ErrorKind::ConnectionAborted)
    );
    assert!(started.elapsed() < Duration::from_secs(5));

    assert!(!host.is_connected());
    assert_eq!(
        host.fs()
            .read(&dir.path().join("before.txt"))
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::NotConnected)
    );
    assert!(host.spawn(&sh("true")).is_err());
    assert!(host.fs().list_files(dir.path(), 10).is_empty());

    host.reconnect().expect("reconnect");
    assert!(host.is_connected());
    assert_eq!(
        host.fs()
            .read(&dir.path().join("before.txt"))
            .expect("read"),
        b"x"
    );
    while rx.try_recv().is_ok() {}
    assert!(
        sees_change(&host, &rx, &dir.path().join("after.txt")),
        "the watch was restored"
    );
}

#[test]
fn disconnect_then_reconnect_in_process() {
    let host = in_process();
    host.disconnect();
    assert!(!host.is_connected());
    assert!(host.fs().metadata(std::path::Path::new("/")).is_err());
    host.reconnect().expect("reconnect");
    assert!(host.fs().is_dir(std::path::Path::new("/")));
}

#[test]
fn files_too_large_for_a_frame_fail_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = in_process();
    let huge = vec![b'x'; 50 * 1024 * 1024];
    let path = dir.path().join("huge.bin");
    let error = host.fs().write_atomic(&path, &huge).expect_err("too large");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    std::fs::write(&path, &huge).expect("write locally");
    let error = host.fs().read(&path).expect_err("too large");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(host.is_connected());
    let metadata = host.fs().metadata(&path).expect("metadata");
    assert_eq!(metadata.len, huge.len() as u64);
}

#[test]
fn the_server_refuses_another_revision() {
    let (client_read, server_write) = io::pipe().expect("pipe");
    let (server_read, mut client_write) = io::pipe().expect("pipe");
    let server = std::thread::spawn(move || ferrum_remote_server::serve(server_read, server_write));
    let hello = Hello {
        revision: REVISION + 1,
        ..Hello::current()
    };
    write_frame(
        &mut client_write,
        CONTROL,
        &encode_control(&ClientMsg::Hello(hello)).expect("encode"),
    )
    .expect("write");
    let mut client_read = client_read;
    let frame = read_frame(&mut client_read).expect("read").expect("frame");
    match decode_control::<ServerMsg>(&frame.body).expect("decode") {
        ServerMsg::Hello(hello) => assert_eq!(hello.revision, REVISION),
        other => panic!("unexpected {other:?}"),
    }
    let error = server.join().expect("join").expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(read_frame(&mut client_read).expect("read").is_none());
}
