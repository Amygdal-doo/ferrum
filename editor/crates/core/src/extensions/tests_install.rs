//! The registry and installs, end to end on disk: a local `file://` git
//! index pointing at `file://` tarballs in a temp dir (no network).

use std::path::{Path, PathBuf};
use std::process::Command;

use super::index::{self, Index};
use super::install::{self, sha256_hex};
use super::store::tests::write_extension;
use super::store::{ExtensionDirs, ExtensionStore, Status};

/// A `.tar.gz` of `src` under a top folder `top/` (GitHub release style).
fn tarball(src: &Path, top: &str) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    builder.append_dir_all(top, src).expect("tar");
    builder.into_inner().expect("tar").finish().expect("gzip")
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git");
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

struct Registry {
    repo: PathBuf,
    files: PathBuf,
}

impl Registry {
    fn new(root: &Path) -> Self {
        let repo = root.join("registry");
        std::fs::create_dir_all(repo.join("extensions")).expect("mkdir");
        git(&repo, &["init", "--quiet"]);
        let files = root.join("downloads");
        std::fs::create_dir_all(&files).expect("mkdir");
        Self { repo, files }
    }

    fn url(&self) -> String {
        format!("file://{}", self.repo.display())
    }

    /// Writes `ocean-<version>.tar.gz` and lists it (newest first) with
    /// `extra` manifest lines; returns the tarball path.
    fn publish(&self, versions: &[(&str, &str)]) {
        let mut entry = String::from("name = \"Ocean\"\ndescription = \"Blue things\"\n");
        for (version, extra) in versions {
            let src = self.files.join(format!("src-{version}"));
            write_extension(&src, "ocean", &format!("themes = [\"deep.toml\"]\n{extra}"));
            std::fs::write(src.join("deep.toml"), "name = \"Ocean Deep\"").expect("write");
            let manifest = std::fs::read_to_string(src.join("extension.toml")).expect("read");
            std::fs::write(
                src.join("extension.toml"),
                manifest.replace("version = \"1.0.0\"", &format!("version = \"{version}\"")),
            )
            .expect("write");
            let bytes = tarball(&src, &format!("ocean-{version}"));
            let file = self.files.join(format!("ocean-{version}.tar.gz"));
            std::fs::write(&file, &bytes).expect("write");
            entry.push_str(&format!(
                "\n[[versions]]\nversion = \"{version}\"\nferrum = \"*\"\nurl = \"file://{}\"\nsha256 = \"{}\"\n",
                file.display(),
                sha256_hex(&bytes)
            ));
        }
        std::fs::write(self.repo.join("extensions/ocean.toml"), entry).expect("write");
        std::fs::write(self.repo.join("extensions/broken.toml"), "name = 3").expect("write");
        git(&self.repo, &["add", "-A"]);
        git(&self.repo, &["commit", "--quiet", "-m", "publish"]);
    }
}

#[test]
fn installs_from_a_git_index_and_updates_with_a_new_grant() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let registry = Registry::new(tmp.path());
    registry.publish(&[("1.0.0", "[capabilities]\nfs = [\"worktree:read\"]")]);
    let dirs = ExtensionDirs::new(tmp.path().join("extensions"));

    index::sync(&registry.url(), &dirs.index).expect("clone");
    let idx = Index::load(&dirs.index);
    assert_eq!(idx.entries().len(), 1);
    assert_eq!(idx.warnings.len(), 1, "{:?}", idx.warnings);
    assert_eq!(idx.search("blue").len(), 1);
    assert!(idx.search("red").is_empty());
    let version = idx
        .get("ocean")
        .and_then(|e| e.latest_compatible())
        .expect("version")
        .clone();

    let mut store = ExtensionStore::load(dirs.clone());
    let staged = install::fetch(&dirs, "ocean", &version).expect("staged");
    assert!(
        !dirs.installed_dir("ocean").exists(),
        "nothing until commit"
    );
    let ask = staged.needs_grant(&store);
    assert!(ask.can_read_worktree());
    staged.commit(&mut store, ask).expect("commit");
    assert_eq!(store.get("ocean").map(|i| i.status()), Some(Status::Active));
    assert!(dirs.installed_dir("ocean/deep.toml").exists());
    assert!(
        std::fs::read_dir(&dirs.staging)
            .map(|d| d.count())
            .unwrap_or(0)
            == 0
    );

    // A new version asking for the network: sync (fetch), see the update,
    // stage it and grant the difference.
    registry.publish(&[
        (
            "1.1.0",
            "[capabilities]\nfs = [\"worktree:read\"]\nnetwork = [\"x.dev\"]",
        ),
        ("1.0.0", "[capabilities]\nfs = [\"worktree:read\"]"),
    ]);
    index::sync(&registry.url(), &dirs.index).expect("fetch");
    let idx = Index::load(&dirs.index);
    // Pinned extensions are not offered updates.
    store.pin("ocean", Some("1.0.0".into())).expect("pin");
    assert!(idx.updates(&store).is_empty());
    store.pin("ocean", None).expect("unpin");
    let updates = idx.updates(&store);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].available.version.to_string(), "1.1.0");
    let staged = install::fetch(&dirs, "ocean", &updates[0].available).expect("staged");
    let wider = staged.needs_grant(&store);
    assert_eq!(wider.network.len(), 1);
    assert!(wider.fs.is_empty());
    let grant = store
        .get("ocean")
        .map(|i| i.state.granted.union(&wider))
        .expect("installed");
    staged.commit(&mut store, grant).expect("update");
    let ocean = store.get("ocean").expect("ocean");
    assert_eq!(ocean.manifest.version.to_string(), "1.1.0");
    assert_eq!(ocean.status(), Status::Active);
    assert!(Index::load(&dirs.index).updates(&store).is_empty());
}

#[test]
fn a_checksum_mismatch_is_rejected() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let registry = Registry::new(tmp.path());
    registry.publish(&[("1.0.0", "")]);
    let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
    index::sync(&registry.url(), &dirs.index).expect("clone");
    let mut version = Index::load(&dirs.index)
        .get("ocean")
        .and_then(|e| e.latest_compatible())
        .cloned()
        .expect("version");
    version.sha256 = "0".repeat(64);
    let error = install::fetch(&dirs, "ocean", &version).expect_err("mismatch");
    assert!(error.contains("checksum"), "{error}");
    assert!(!dirs.installed_dir("ocean").exists());
}

#[test]
fn an_interrupted_unpack_leaves_nothing_installed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
    let src = tmp.path().join("src");
    write_extension(&src, "ocean", "");
    std::fs::write(src.join("big.txt"), "x".repeat(200_000)).expect("write");
    let bytes = tarball(&src, "ocean");
    let truncated = &bytes[..bytes.len() / 2];
    assert!(install::stage(&dirs, truncated, Some("ocean")).is_err());
    assert!(!dirs.installed_dir("ocean").exists());
    assert_eq!(
        std::fs::read_dir(&dirs.staging)
            .map(|d| d.count())
            .unwrap_or(0),
        0
    );

    // The wrong extension, and a staged install that is dropped.
    assert!(install::stage(&dirs, &bytes, Some("other")).is_err());
    let staged = install::stage(&dirs, &bytes, None).expect("staged");
    drop(staged);
    assert_eq!(
        std::fs::read_dir(&dirs.staging)
            .map(|d| d.count())
            .unwrap_or(0),
        0
    );

    // A crash mid-unpack leaves a staging folder: the next load removes it.
    std::fs::create_dir_all(dirs.staging.join("install-1")).expect("mkdir");
    let store = ExtensionStore::load(dirs.clone());
    assert!(store.installed().is_empty());
    assert!(!dirs.staging.exists());
}

#[test]
fn archives_cannot_escape_the_folder() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    let data = b"evil";
    let mut header = tar::Header::new_old();
    let name = b"../evil.txt";
    header.as_old_mut().name[..name.len()].copy_from_slice(name);
    header.set_size(data.len() as u64);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    builder.append(&header, &data[..]).expect("append");
    let bytes = builder.into_inner().expect("tar").finish().expect("gzip");
    let error = install::stage(&dirs, &bytes, None).expect_err("escape");
    assert!(error.contains("leaves the folder"), "{error}");
    assert!(!tmp.path().join("extensions/evil.txt").exists());
}

#[test]
fn downloads_refuse_plain_http() {
    assert!(install::download("http://example.com/x.tar.gz").is_err());
    assert!(install::download("file:///definitely/missing.tar.gz").is_err());
    assert!(install::verify_sha256(b"abc", &sha256_hex(b"abc")).is_ok());
}
