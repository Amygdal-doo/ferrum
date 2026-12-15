//! Picking the server build for a remote platform.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use ferrumeditor_remote::{Platform, ServerBinaries};

#[test]
fn uname_output_maps_to_a_platform() {
    let cases = [
        ("Linux x86_64", Some(Platform::LinuxX86_64)),
        ("Linux aarch64\n", Some(Platform::LinuxAarch64)),
        ("Linux arm64", Some(Platform::LinuxAarch64)),
        ("Darwin arm64", Some(Platform::MacAarch64)),
        ("Darwin x86_64", Some(Platform::MacX86_64)),
        ("Linux armv7l", None),
        ("FreeBSD amd64", None),
        ("", None),
    ];
    for (uname, platform) in cases {
        assert_eq!(Platform::from_uname(uname), platform, "{uname:?}");
    }
}

#[test]
fn file_names_follow_the_target_triples() {
    let names: Vec<String> = Platform::ALL.iter().map(|p| p.file_name()).collect();
    assert_eq!(
        names,
        [
            "ferrum-remote-server-x86_64-unknown-linux-musl",
            "ferrum-remote-server-aarch64-unknown-linux-musl",
            "ferrum-remote-server-x86_64-apple-darwin",
            "ferrum-remote-server-aarch64-apple-darwin",
        ]
    );
}

#[test]
fn the_env_override_wins_over_the_app_directory() {
    let exe = Some(PathBuf::from(
        "/Applications/Ferrum.app/Contents/MacOS/ferrum",
    ));
    assert_eq!(
        ServerBinaries::resolve(Some(OsString::from("/opt/servers")), exe.clone()),
        Some(ServerBinaries::new("/opt/servers"))
    );
    assert_eq!(
        ServerBinaries::resolve(Some(OsString::new()), exe.clone()),
        Some(ServerBinaries::new(
            "/Applications/Ferrum.app/Contents/Resources/remote-server"
        ))
    );
    assert_eq!(
        ServerBinaries::resolve(None, exe),
        Some(ServerBinaries::new(
            "/Applications/Ferrum.app/Contents/Resources/remote-server"
        ))
    );
    assert_eq!(ServerBinaries::resolve(None, None), None);
}

#[test]
fn outside_an_app_bundle_the_builds_sit_next_to_the_executable() {
    let cases = [
        ("/opt/ferrum/editor/ferrumeditor", "/opt/ferrum/editor"),
        (
            "/home/me/.ferrum/apps/editor/1.2.0/ferrumeditor",
            "/home/me/.ferrum/apps/editor/1.2.0",
        ),
        // `Contents/MacOS` outside a `.app` is just a directory.
        ("/tmp/Contents/MacOS/ferrumeditor", "/tmp/Contents/MacOS"),
        ("/repo/target/release/ferrumeditor", "/repo/target/release"),
    ];
    for (exe, dir) in cases {
        assert_eq!(
            ServerBinaries::resolve(None, Some(PathBuf::from(exe))),
            Some(ServerBinaries::new(dir)),
            "{exe}"
        );
    }
}

#[test]
fn a_plain_build_serves_only_this_machines_platform() {
    let bins = ServerBinaries::new("/srv");
    let only = |names: &'static [&'static str]| {
        move |p: &Path| names.iter().any(|n| p == Path::new("/srv").join(n))
    };
    let exact = only(&[
        "ferrum-remote-server-aarch64-apple-darwin",
        "ferrum-remote-server",
    ]);
    assert_eq!(
        bins.for_platform_with(Platform::MacAarch64, Some(Platform::MacAarch64), exact),
        Some(PathBuf::from(
            "/srv/ferrum-remote-server-aarch64-apple-darwin"
        ))
    );
    let plain = only(&["ferrum-remote-server"]);
    assert_eq!(
        bins.for_platform_with(Platform::MacAarch64, Some(Platform::MacAarch64), plain),
        Some(PathBuf::from("/srv/ferrum-remote-server"))
    );
    assert_eq!(
        bins.for_platform_with(Platform::LinuxX86_64, Some(Platform::MacAarch64), plain),
        None
    );
}

#[test]
fn a_missing_build_names_the_file_expected() {
    let tmp = tempfile::tempdir().expect("tmp");
    let bins = ServerBinaries::new(tmp.path());
    let error = bins
        .for_platform(Platform::LinuxAarch64)
        .expect_err("missing");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        error
            .to_string()
            .contains("ferrum-remote-server-aarch64-unknown-linux-musl")
    );
    let file = tmp.path().join(Platform::LinuxAarch64.file_name());
    std::fs::write(&file, b"x").expect("write");
    assert_eq!(
        bins.for_platform(Platform::LinuxAarch64).expect("found"),
        file
    );
}
