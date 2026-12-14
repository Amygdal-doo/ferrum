//! End to end against a real Docker. Opt-in: set `FERRUM_TEST_DOCKER=1`
//! and `FERRUM_REMOTE_SERVER_DIR` to a directory holding the Linux server
//! for the engine's architecture (e.g.
//! `ferrum-remote-server-aarch64-unknown-linux-musl`), then run
//! `cargo test -p ferrumeditor-remote --test devcontainer_e2e -- --ignored`.
//! It pulls `alpine:3` and removes the container it creates.

use std::path::Path;

use ferrumeditor_host::Host;
use ferrumeditor_remote::devcontainer::{self, Docker};
use ferrumeditor_remote::{Installer, ServerBinaries};

#[test]
#[ignore = "needs FERRUM_TEST_DOCKER, a running Docker and a Linux server build"]
fn devcontainer_end_to_end() {
    if std::env::var_os("FERRUM_TEST_DOCKER").is_none() {
        eprintln!("FERRUM_TEST_DOCKER is not set; skipped");
        return;
    }
    let binaries = ServerBinaries::locate().expect("FERRUM_REMOTE_SERVER_DIR");
    let docker = Docker::detect().expect("docker");
    let folder = tempfile::tempdir().expect("folder");
    std::fs::create_dir(folder.path().join(".devcontainer")).expect("dir");
    std::fs::write(
        folder.path().join(".devcontainer/devcontainer.json"),
        r#"{
            // a comment, and a trailing comma
            "image": "alpine:3",
            "containerEnv": { "FERRUM_E2E": "1" },
            "postCreateCommand": "touch /tmp/created",
        }"#,
    )
    .expect("config");
    std::fs::write(folder.path().join("hello.txt"), "hi").expect("file");

    let result = devcontainer::open(folder.path(), &docker, Installer::new(binaries), &mut |s| {
        eprintln!("{s}")
    });
    let (host, running) = match result {
        Ok(ok) => ok,
        Err(error) => panic!("open failed: {error}"),
    };
    let cleanup = || {
        docker
            .run(
                vec!["rm".into(), "-f".into(), running.id.clone()],
                "docker rm",
            )
            .ok();
    };
    let checks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(running.created);
        let hello = Path::new(&running.workspace_folder).join("hello.txt");
        assert_eq!(host.fs().read_to_string(&hello).expect("read"), "hi");
        assert!(host.fs().is_file(Path::new("/tmp/created")));
        // A second open finds the same container by its labels.
        let plan = devcontainer::plan(folder.path()).expect("plan");
        let again = devcontainer::run::up(&docker, &plan, &mut |_| {}).expect("again");
        assert_eq!(again.id, running.id);
        assert!(!again.created);
    }));
    cleanup();
    if let Err(panic) = checks {
        std::panic::resume_unwind(panic);
    }
}
