//! The probe and upload scripts, run for real by this machine's `sh` with
//! a temporary `$HOME` standing in for the remote side.

#![cfg(unix)]

mod common;

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ferrumeditor_remote::install::{
    Probe, RemoteShell, install_dir, parse_probe, sha256_hex, upload_script,
};
use ferrumeditor_remote::runner::Output;
use ferrumeditor_remote::{Installer, Platform, ServerBinaries};

/// `sh -c` here, with `home` as `$HOME`.
struct LocalShell {
    home: PathBuf,
}

impl RemoteShell for LocalShell {
    fn sh(&self, script: &str, stdin: Option<Vec<u8>>) -> io::Result<Output> {
        use std::io::Write;
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(script)
            .env("HOME", &self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().expect("stdin");
        input.write_all(&stdin.unwrap_or_default())?;
        drop(input);
        let out = child.wait_with_output()?;
        Ok(Output {
            success: out.status.success(),
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    fn label(&self) -> String {
        "local sh".into()
    }
}

/// A fake "server": a script answering `--version` like the real one.
fn fake_server(version: &str) -> Vec<u8> {
    format!(
        "#!/bin/sh\necho '{}'\n",
        ferrumeditor_remote::install::version_line(version)
    )
    .into_bytes()
}

fn setup(version: &str) -> (tempfile::TempDir, LocalShell, Installer) {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home dir");
    std::fs::create_dir(&home).expect("home");
    let bins = tmp.path().join("bins");
    std::fs::create_dir(&bins).expect("bins");
    let platform = Platform::local().expect("a supported test platform");
    std::fs::write(bins.join(platform.file_name()), fake_server(version)).expect("bin");
    let installer = Installer::with_version(version, ServerBinaries::new(&bins));
    (tmp, LocalShell { home }, installer)
}

fn installed_file(shell: &LocalShell, version: &str) -> PathBuf {
    Path::new(&install_dir(&shell.home.display().to_string(), version)).join("ferrum-remote-server")
}

#[test]
fn probe_reports_platform_and_home() {
    let (_tmp, shell, installer) = setup("1.2.3");
    let probe = installer.probe(&shell).expect("probe");
    assert_eq!(probe.platform, Platform::local());
    assert_eq!(Path::new(&probe.home), shell.home);
    assert_eq!(probe.installed_sha256, None);
}

#[test]
fn upload_installs_then_the_copy_is_reused() {
    let (_tmp, shell, installer) = setup("1.2.3");
    let first = installer.ensure(&shell, false).expect("upload");
    assert!(first.uploaded);
    let file = installed_file(&shell, "1.2.3");
    assert_eq!(Path::new(&first.path), file);
    let bytes = std::fs::read(&file).expect("installed");
    assert_eq!(bytes, fake_server("1.2.3"));
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).expect("meta").permissions().mode();
        assert_ne!(mode & 0o111, 0, "executable");
    }
    // No temporary file is left behind.
    let leftovers: Vec<_> = std::fs::read_dir(file.parent().expect("dir"))
        .expect("dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty());

    let probe = installer.probe(&shell).expect("probe");
    let sha = probe.installed_sha256.clone().expect("sha line");
    if !sha.is_empty() {
        assert_eq!(sha, sha256_hex(&bytes));
    }
    assert_eq!(
        probe.installed_version.as_deref(),
        Some(ferrumeditor_remote::install::version_line("1.2.3").as_str())
    );
    assert!(!installer.ensure(&shell, false).expect("reuse").uploaded);
    assert!(installer.ensure(&shell, true).expect("forced").uploaded);
}

#[test]
fn a_wrong_checksum_leaves_nothing_installed() {
    let (_tmp, shell, _installer) = setup("1.2.3");
    let dir = install_dir(&shell.home.display().to_string(), "1.2.3");
    let out = shell
        .sh(&upload_script(&dir, "0000"), Some(b"payload".to_vec()))
        .expect("ran");
    let has_tool = shell
        .sh("command -v sha256sum || command -v shasum", None)
        .expect("ran")
        .success;
    if has_tool {
        let error = out.check("upload").expect_err("mismatch");
        assert!(error.to_string().contains("checksum mismatch"), "{error}");
        assert!(!installed_file(&shell, "1.2.3").exists());
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 0);
    }
}

#[test]
fn probe_output_parsing() {
    let probe = parse_probe("Linux x86_64\nhome:/root\nsha256:abc\nversion:v\n").expect("probe");
    assert_eq!(
        probe,
        Probe {
            uname: "Linux x86_64".into(),
            platform: Some(Platform::LinuxX86_64),
            home: "/root".into(),
            installed_sha256: Some("abc".into()),
            installed_version: Some("v".into()),
        }
    );
    assert!(parse_probe("").is_err());
    assert!(parse_probe("Linux x86_64\nhome:\n").is_err());
    assert_eq!(install_dir("/root/", "1.0"), "/root/.ferrum/remote/1.0");
}

#[test]
fn odd_versions_are_refused_before_reaching_a_shell() {
    let (_tmp, shell, _) = setup("1.2.3");
    let installer = Installer::with_version("1.0; rm -rf ~", ServerBinaries::new("/nowhere"));
    let error = installer.probe(&shell).expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}
