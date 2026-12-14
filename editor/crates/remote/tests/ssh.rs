//! SSH: argument lists, ssh_config hosts, ControlMaster, probe and upload
//! — all against a fake runner; no ssh is started.

mod common;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FakeRunner, binaries, is_probe, is_upload, last_arg};
use ferrumeditor_host::HostId;
use ferrumeditor_remote::install::{sha256_hex, version_line};
use ferrumeditor_remote::runner::Output;
use ferrumeditor_remote::ssh::{control_dir_for, sh_command, ssh_args};
use ferrumeditor_remote::{
    Askpass, Connection, Installer, Loopback, Platform, Reinstall, SshOptions, SshTarget,
    SshTransport, Transport, connect_installing,
};
use ferrumeditor_remote_proto::{
    CONTROL, ClientMsg, Hello, REVISION, ServerMsg, decode_control, encode_control, read_frame,
    write_frame,
};
use ferrumterm_net::SavedHost;
use ferrumterm_net::ssh_config;

const BINARY: &[u8] = b"\x7fELF fake server";

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn args_for_an_alias_with_control_master_and_batch_mode() {
    let target = SshTarget::alias("devbox");
    let args = ssh_args(
        "/usr/bin/ssh",
        &target.host,
        Some(Path::new("/h/.ferrum/editor/remote/cm")),
        true,
        "uname -sm",
    )
    .expect("args");
    assert_eq!(
        args,
        strings(&[
            "/usr/bin/ssh",
            "-T",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "BatchMode=yes",
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPath=/h/.ferrum/editor/remote/cm/%C",
            "-o",
            "ControlPersist=60",
            "--",
            "devbox",
            "uname -sm",
        ])
    );
    assert_eq!(target.host_id(), HostId::Ssh("devbox".into()));
}

#[test]
fn args_for_a_saved_host_without_control_or_batch() {
    let target = SshTarget::saved(SavedHost {
        name: "box".into(),
        user: Some("me".into()),
        host: "box.example.com".into(),
        port: Some(2222),
        identity_file: Some("/keys/id".into()),
        jump_host: Some("ops@bastion".into()),
        startup_command: Some("ignored for the server".into()),
    });
    let args = ssh_args("ssh", &target.host, None, false, "x --stdio").expect("args");
    assert!(!args.iter().any(|a| a.contains("BatchMode")));
    assert!(!args.iter().any(|a| a.contains("Control")));
    assert_eq!(
        args[args.len() - 9..],
        strings(&[
            "-p",
            "2222",
            "-i",
            "/keys/id",
            "-J",
            "ops@bastion",
            "--",
            "me@box.example.com",
            "x --stdio",
        ])
    );
}

#[test]
fn option_injection_is_refused() {
    let alias = SshTarget::alias("-oProxyCommand=touch /tmp/pwned");
    let error = ssh_args("ssh", &alias.host, None, true, "true").expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let saved = SshTarget::saved(SavedHost {
        name: "x".into(),
        host: "-oProxyCommand=x".into(),
        ..SavedHost::default()
    });
    assert!(ssh_args("ssh", &saved.host, None, true, "true").is_err());
}

#[test]
fn ssh_config_hosts_connect_by_alias_so_ssh_applies_the_config() {
    let home = Path::new("/home/me");
    let hosts = ssh_config::parse(
        "Host *\n  User everyone\n\nHost prod\n  HostName 10.0.0.5\n  User deploy\n  Port 2222\n  ProxyJump bastion\n",
        home,
    );
    let prod = hosts.iter().find(|h| h.alias == "prod").expect("prod");
    assert_eq!(prod.port, Some(2222));
    let target = SshTarget::alias(prod.alias.clone());
    let args = ssh_args("ssh", &target.host, None, true, "true").expect("args");
    // Port, user and jump host stay in the config, where ssh reads them.
    assert_eq!(args[args.len() - 3..], strings(&["--", "prod", "true"]));
    assert!(!args.contains(&"2222".to_owned()));
}

#[test]
fn scripts_are_quoted_for_any_login_shell() {
    assert_eq!(sh_command("echo 'hi'"), r#"sh -c 'echo '\''hi'\'''"#);
}

#[test]
fn the_control_dir_lives_under_the_ferrum_user_dir() {
    if cfg!(windows) {
        assert_eq!(control_dir_for(None, Some("/home/me".into())), None);
        return;
    }
    assert_eq!(
        control_dir_for(None, Some("/home/me".into())),
        Some(PathBuf::from("/home/me/.ferrum/editor/remote/cm"))
    );
    assert_eq!(
        control_dir_for(Some("/tmp/fe".into()), Some("/home/me".into())),
        Some(PathBuf::from("/tmp/fe/remote/cm"))
    );
    assert_eq!(control_dir_for(None, None), None);
    // Too long for a Unix socket path once %C is added: no ControlMaster.
    let long = format!("/{}", "x".repeat(80));
    assert_eq!(control_dir_for(Some(long.into()), None), None);
}

/// A transport over a fake runner, ControlMaster in `control`.
fn transport(
    runner: &FakeRunner,
    bins: &Path,
    control: Option<PathBuf>,
    askpass: Option<Askpass>,
) -> SshTransport {
    SshTransport::new(
        SshTarget::alias("devbox"),
        Installer::with_version("1.2.3", binaries(bins, Platform::LinuxX86_64, BINARY)),
        SshOptions {
            ssh: "ssh".into(),
            control_dir: control,
            askpass,
            runner: Arc::new(runner.clone()),
        },
    )
}

fn probe_reply(extra: &str) -> Output {
    Output::ok(format!("Linux x86_64\nhome:/home/me\n{extra}"))
}

#[test]
fn probe_then_upload_through_the_control_master() {
    let tmp = tempfile::tempdir().expect("tmp");
    let control = tmp.path().join("cm");
    let sha = sha256_hex(BINARY);
    let reply = sha.clone();
    let runner = FakeRunner::new(move |inv| {
        if is_probe(inv) {
            probe_reply("")
        } else {
            Output::ok(format!("sha256:{reply}\n"))
        }
    });
    let ssh = transport(&runner, tmp.path(), Some(control.clone()), None);
    let installed = ssh.ensure_installed().expect("installed");
    assert_eq!(
        installed.path,
        "/home/me/.ferrum/remote/1.2.3/ferrum-remote-server"
    );
    assert!(installed.uploaded);
    assert_eq!(installed.platform, Platform::LinuxX86_64);

    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    let control_path = format!("ControlPath={}", control.join("%C").display());
    for call in &calls {
        assert_eq!(call.program, PathBuf::from("ssh"));
        assert!(call.args.contains(&control_path), "{:?}", call.args);
        assert!(call.args.contains(&"BatchMode=yes".to_owned()));
        assert!(last_arg(call).starts_with("sh -c '"));
    }
    assert!(control.is_dir(), "control dir created");
    let upload = &calls[1];
    assert!(is_upload(upload));
    assert_eq!(upload.stdin.as_deref(), Some(BINARY));
    let script = last_arg(upload);
    assert!(script.contains("mkdir -p \"$d\""));
    assert!(script.contains("/home/me/.ferrum/remote/1.2.3"));
    assert!(script.contains(&sha));
    assert!(script.contains("chmod +x \"$t\""));
    assert!(script.contains("mv -f \"$t\" \"$d/ferrum-remote-server\""));

    // Cached: the next connect does not probe again.
    ssh.ensure_installed().expect("cached");
    assert_eq!(runner.calls().len(), 2);
}

#[test]
fn a_matching_copy_is_reused() {
    let tmp = tempfile::tempdir().expect("tmp");
    let sha = sha256_hex(BINARY);
    let runner = FakeRunner::new(move |_| probe_reply(&format!("sha256:{sha}\nversion:old\n")));
    let installed = transport(&runner, tmp.path(), None, None)
        .ensure_installed()
        .expect("installed");
    assert!(!installed.uploaded);
    assert_eq!(runner.calls().len(), 1);
}

#[test]
fn without_a_sha_tool_the_version_decides() {
    let tmp = tempfile::tempdir().expect("tmp");
    let same =
        FakeRunner::new(|_| probe_reply(&format!("sha256:\nversion:{}\n", version_line("1.2.3"))));
    assert!(
        !transport(&same, tmp.path(), None, None)
            .ensure_installed()
            .expect("reused")
            .uploaded
    );
    let other = FakeRunner::new(|inv| {
        if is_probe(inv) {
            probe_reply("sha256:\nversion:ferrum-remote-server 1.2.2 (protocol revision 1)\n")
        } else {
            Output::ok("sha256:\n")
        }
    });
    assert!(
        transport(&other, tmp.path(), None, None)
            .ensure_installed()
            .expect("uploaded")
            .uploaded
    );
    assert_eq!(other.calls().len(), 2);
}

#[test]
fn a_different_copy_is_replaced_and_a_bad_checksum_fails() {
    let tmp = tempfile::tempdir().expect("tmp");
    let runner = FakeRunner::new(|inv| {
        if is_probe(inv) {
            probe_reply("sha256:0000\nversion:x\n")
        } else {
            Output::ok("sha256:ffff\n")
        }
    });
    let error = transport(&runner, tmp.path(), None, None)
        .ensure_installed()
        .expect_err("mismatch");
    assert!(error.to_string().contains("checksum mismatch"), "{error}");
    assert_eq!(runner.calls().len(), 2);
}

#[test]
fn ssh_failures_carry_its_stderr() {
    let tmp = tempfile::tempdir().expect("tmp");
    let runner =
        FakeRunner::new(|_| Output::failed(255, "me@devbox: Permission denied (publickey).\n"));
    let error = transport(&runner, tmp.path(), None, None)
        .ensure_installed()
        .expect_err("denied");
    let text = error.to_string();
    assert!(text.contains("ssh devbox"), "{text}");
    assert!(text.contains("Permission denied (publickey)"), "{text}");
}

#[test]
fn an_unknown_platform_or_missing_build_is_explained() {
    let tmp = tempfile::tempdir().expect("tmp");
    let runner = FakeRunner::new(|_| Output::ok("FreeBSD amd64\nhome:/home/me\n"));
    let error = transport(&runner, tmp.path(), None, None)
        .ensure_installed()
        .expect_err("unsupported");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("FreeBSD amd64"));

    let runner = FakeRunner::new(|_| Output::ok("Linux aarch64\nhome:/home/me\n"));
    let error = transport(&runner, tmp.path(), None, None)
        .ensure_installed()
        .expect_err("no arm build");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        error
            .to_string()
            .contains("ferrum-remote-server-aarch64-unknown-linux-musl")
    );
}

#[test]
fn a_broken_control_socket_is_dropped_and_the_command_retried() {
    let tmp = tempfile::tempdir().expect("tmp");
    let sha = sha256_hex(BINARY);
    let runner = FakeRunner::new(move |inv| {
        if inv.args.iter().any(|a| a.starts_with("ControlPath=")) {
            Output::failed(
                255,
                "unix_listener: path \"/x/%C\" too long for Unix domain socket\n",
            )
        } else {
            probe_reply(&format!("sha256:{sha}\n"))
        }
    });
    let ssh = transport(&runner, tmp.path(), Some(tmp.path().join("cm")), None);
    ssh.ensure_installed()
        .expect("installed without the master");
    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].args.iter().any(|a| a.starts_with("ControlPath=")));
    assert!(!calls[1].args.iter().any(|a| a.starts_with("ControlPath=")));
    // Off for good: the next probe goes straight without it.
    ssh.probe().expect("probe");
    assert!(
        !runner.calls()[2]
            .args
            .iter()
            .any(|a| a.starts_with("ControlPath="))
    );
}

#[test]
fn the_stdio_connection_never_uses_the_master() {
    let tmp = tempfile::tempdir().expect("tmp");
    let runner = FakeRunner::new(|_| Output::ok(""));
    let ssh = transport(&runner, tmp.path(), Some(tmp.path().join("cm")), None);
    let inv = ssh
        .stdio_invocation("/home/o'neil/.ferrum/remote/1.2.3/ferrum-remote-server")
        .expect("stdio");
    assert!(!inv.args.iter().any(|a| a.contains("Control")));
    assert_eq!(
        inv.args[inv.args.len() - 3..],
        strings(&[
            "--",
            "devbox",
            r"'/home/o'\''neil/.ferrum/remote/1.2.3/ferrum-remote-server' --stdio",
        ])
    );
}

#[cfg(unix)]
#[test]
fn askpass_prompts_reach_the_app_and_turn_batch_mode_off() {
    use ferrumeditor_remote::askpass::{ASKPASS_SOCKET_ENV, AskpassSession, ask};

    let askpass = Askpass::new("/Applications/Ferrum.app/ferrum", |prompt| {
        if prompt.confirm {
            Some("yes".into())
        } else if prompt.text.contains("password") {
            Some("hunter2".into())
        } else {
            None
        }
    });
    let session = AskpassSession::start(&askpass).expect("session");
    let env = session.env();
    let get = |key: &str| {
        env.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| PathBuf::from(v))
    };
    assert_eq!(
        get("SSH_ASKPASS"),
        Some(PathBuf::from("/Applications/Ferrum.app/ferrum"))
    );
    assert_eq!(get("SSH_ASKPASS_REQUIRE"), Some(PathBuf::from("force")));
    let socket = get(ASKPASS_SOCKET_ENV).expect("socket");
    let host_key = "The authenticity of host 'devbox' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?";
    assert_eq!(ask(&socket, host_key).expect("ask").as_deref(), Some("yes"));
    assert_eq!(
        ask(&socket, "me@devbox's password:")
            .expect("ask")
            .as_deref(),
        Some("hunter2")
    );
    assert_eq!(ask(&socket, "Enter PIN for key:").expect("ask"), None);
    drop(session);
    assert!(!socket.exists(), "socket removed with its session");

    let tmp = tempfile::tempdir().expect("tmp");
    let runner = FakeRunner::new(|_| probe_reply(""));
    transport(&runner, tmp.path(), None, Some(askpass))
        .probe()
        .expect("probe");
    let call = &runner.calls()[0];
    assert!(!call.args.contains(&"BatchMode=yes".to_owned()));
    assert!(call.env.iter().any(|(k, _)| k == ASKPASS_SOCKET_ENV));
}

/// A transport whose server always speaks another revision.
#[derive(Clone)]
struct Skewed {
    reinstalls: Arc<AtomicUsize>,
    revision: u32,
}

impl Transport for Skewed {
    fn connect(&self) -> io::Result<Connection> {
        let revision = self.revision;
        Loopback::in_process(move |mut reader, mut writer| {
            let frame = read_frame(&mut reader).expect("read").expect("frame");
            let _: ClientMsg = decode_control(&frame.body).expect("decode");
            let hello = ServerMsg::Hello(Hello {
                revision,
                ..Hello::current()
            });
            write_frame(
                &mut writer,
                CONTROL,
                &encode_control(&hello).expect("encode"),
            )
            .expect("write");
        })
        .connect()
    }
}

impl Reinstall for Skewed {
    fn reinstall(&self) -> io::Result<()> {
        self.reinstalls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_protocol_mismatch_reinstalls_once() {
    let skewed = Skewed {
        reinstalls: Arc::default(),
        revision: REVISION + 1,
    };
    let error = connect_installing(HostId::Ssh("devbox".into()), skewed.clone())
        .err()
        .expect("still skewed");
    assert!(ferrumeditor_remote::version_mismatch(&error).is_some());
    assert_eq!(skewed.reinstalls.load(Ordering::SeqCst), 1);

    let current = Skewed {
        reinstalls: Arc::default(),
        revision: REVISION,
    };
    connect_installing(HostId::Ssh("devbox".into()), current.clone()).expect("connected");
    assert_eq!(current.reinstalls.load(Ordering::SeqCst), 0);
}

#[test]
fn reinstall_uploads_over_a_matching_copy() {
    let tmp = tempfile::tempdir().expect("tmp");
    let sha = sha256_hex(BINARY);
    let reply = sha.clone();
    let runner = FakeRunner::new(move |inv| {
        if is_probe(inv) {
            probe_reply(&format!("sha256:{reply}\n"))
        } else {
            Output::ok(format!("sha256:{reply}\n"))
        }
    });
    let ssh = transport(&runner, tmp.path(), None, None);
    assert!(!ssh.ensure_installed().expect("reused").uploaded);
    ssh.reinstall().expect("reinstalled");
    let calls = runner.calls();
    assert_eq!(calls.len(), 3);
    assert!(is_upload(&calls[2]));
}

#[cfg(unix)]
#[test]
fn when_ssh_gives_up_its_stderr_is_the_connect_error() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tmp");
    // Stands in for ssh: complains and exits like a refused login.
    let fake_ssh = tmp.path().join("fake-ssh");
    std::fs::write(
        &fake_ssh,
        "#!/bin/sh\necho 'me@devbox: Permission denied (publickey).' >&2\nexit 255\n",
    )
    .expect("script");
    std::fs::set_permissions(&fake_ssh, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let sha = sha256_hex(BINARY);
    let runner = FakeRunner::new(move |_| probe_reply(&format!("sha256:{sha}\n")));
    let ssh = SshTransport::new(
        SshTarget::alias("devbox"),
        Installer::with_version("1.2.3", binaries(tmp.path(), Platform::LinuxX86_64, BINARY)),
        SshOptions {
            ssh: fake_ssh.display().to_string(),
            control_dir: None,
            askpass: None,
            runner: Arc::new(runner),
        },
    );
    let error = connect_installing(HostId::Ssh("devbox".into()), ssh)
        .err()
        .expect("refused");
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    assert!(
        error.to_string().contains("Permission denied (publickey)"),
        "{error}"
    );
}
