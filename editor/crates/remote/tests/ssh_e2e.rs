//! End to end over a real `ssh`. Opt-in: set `FERRUM_TEST_SSH` to a host
//! that logs in without a prompt (e.g. `localhost` with your key in
//! `authorized_keys`), build the server (`cargo build -p
//! ferrumeditor-remote-server`), then run
//! `cargo test -p ferrumeditor-remote --test ssh_e2e -- --ignored`.
//! It installs the server under that host's `~/.ferrum/remote/`.

use std::path::{Path, PathBuf};

use ferrumeditor_host::Host;
use ferrumeditor_remote::binaries::SERVER_DIR_ENV;
use ferrumeditor_remote::{
    Installer, ServerBinaries, SshOptions, SshTarget, SshTransport, connect_installing,
};

/// `$FERRUM_REMOTE_SERVER_DIR`, else this workspace's `target/debug`.
fn binaries() -> ServerBinaries {
    std::env::var_os(SERVER_DIR_ENV).map_or_else(
        || ServerBinaries::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/debug")),
        ServerBinaries::new,
    )
}

#[test]
#[ignore = "needs FERRUM_TEST_SSH and a reachable ssh host"]
fn ssh_end_to_end() {
    let Some(host) = std::env::var("FERRUM_TEST_SSH")
        .ok()
        .filter(|h| !h.is_empty())
    else {
        eprintln!("FERRUM_TEST_SSH is not set; skipped");
        return;
    };
    // Short, so the ControlMaster socket path fits.
    let control = tempfile::Builder::new()
        .prefix("fcm")
        .tempdir_in("/tmp")
        .expect("control dir");
    let target = SshTarget::alias(host);
    let ssh = SshTransport::new(
        target.clone(),
        Installer::new(binaries()),
        SshOptions {
            control_dir: Some(control.path().to_path_buf()),
            ..SshOptions::default()
        },
    );
    let remote = connect_installing(target.host_id(), ssh.clone()).expect("connected");
    let hello = remote.server().expect("hello");
    assert_eq!(hello.version, env!("CARGO_PKG_VERSION"));
    let probe = ssh.probe().expect("probe");
    let installed = PathBuf::from(&probe.home).join(format!(
        ".ferrum/remote/{}/ferrum-remote-server",
        env!("CARGO_PKG_VERSION")
    ));
    assert!(remote.fs().is_file(&installed));
    remote.reconnect().expect("reconnected");
    assert!(remote.fs().is_dir(Path::new(&probe.home)));
}
