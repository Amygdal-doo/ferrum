use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::*;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "src/debug.rs",
        "/// Sends breakpoints to the adapter.\nfn send_breakpoints(lines: &[usize]) {\n    let _ = lines;\n}\n\nfn unrelated() {\n    println!(\"hello\");\n}\n",
    );
    write(
        root,
        "src/net.py",
        "class HttpClient:\n    def fetch(self, url):\n        return url\n",
    );
    write(
        root,
        "notes.md",
        "# Notes\n\nThe http client retries twice.\n",
    );
    write(root, "target/out.rs", "fn send_breakpoints() {}\n");
    write(root, ".gitignore", "target/\n");
    dir
}

fn refresh(index: &mut Index) -> RefreshStats {
    index.refresh(&AtomicBool::new(false))
}

#[test]
fn ranks_definitions_and_respects_gitignore() {
    let dir = project();
    let mut index = Index::new(dir.path());
    let stats = refresh(&mut index);
    assert_eq!(stats.files, 4, "target/ is ignored");
    let hits = index.search("send breakpoints", 5);
    assert_eq!(hits[0].path, "src/debug.rs");
    assert_eq!(hits[0].symbol.as_deref(), Some("send_breakpoints"));
    assert_eq!((hits[0].start_line, hits[0].end_line), (0, 4));
    assert!(hits.iter().all(|h| !h.path.starts_with("target")));

    let hits = index.search("HTTP client", 5);
    assert_eq!(hits[0].path, "src/net.py");
    assert_eq!(hits[0].kind, "class");
    assert!(hits.iter().any(|h| h.path == "notes.md"));
    assert!(index.search("nothing_like_this", 5).is_empty());
}

#[test]
fn updates_incrementally_and_drops_deleted_files() {
    let dir = project();
    let root = dir.path();
    let mut index = Index::new(root);
    refresh(&mut index);
    assert_eq!(refresh(&mut index).updated, 0, "nothing changed");

    write(
        root,
        "src/net.py",
        "def download_archive(url):\n    return url\n",
    );
    assert!(index.update_paths(&[root.join("src/net.py")]));
    assert!(
        index
            .search("HttpClient", 5)
            .iter()
            .all(|h| h.path != "src/net.py")
    );
    assert_eq!(index.search("download archive", 5)[0].path, "src/net.py");

    write(root, "src/new.go", "package x\n\nfunc Archive() {}\n");
    assert!(
        !index.update_paths(&[root.join("src/new.go")]),
        "new files ask for a walk"
    );
    std::fs::remove_file(root.join("notes.md")).expect("rm");
    let stats = refresh(&mut index);
    assert_eq!((stats.updated, stats.removed), (1, 1));
    assert!(index.search("retries", 5).is_empty());
    assert_eq!(index.search("Archive", 5).len(), 2);
}

#[test]
fn saves_and_loads_from_the_cache() {
    let dir = project();
    let root = dir.path();
    let mut index = Index::new(root);
    refresh(&mut index);
    let cache = dir.path().join("cache/index.idx");
    save(&index, &cache).expect("save");
    let loaded = load(&cache, root).expect("load");
    assert_eq!(loaded.file_count(), index.file_count());
    assert_eq!(loaded.chunk_count(), index.chunk_count());
    assert_eq!(
        loaded.search("send breakpoints", 3),
        index.search("send breakpoints", 3)
    );
    assert!(load(&cache, Path::new("/elsewhere")).is_none());
    std::fs::write(&cache, b"FIDX\x09").expect("write");
    assert!(load(&cache, root).is_none(), "other versions are ignored");
}

#[test]
fn compaction_keeps_results() {
    let dir = project();
    let root = dir.path();
    let mut index = Index::new(root);
    refresh(&mut index);
    write(root, "src/debug.rs", "fn send_breakpoints() {}\n");
    index.update_paths(&[root.join("src/debug.rs")]);
    let before = index.search("send breakpoints", 5);
    index.compact();
    assert_eq!(index.search("send breakpoints", 5), before);
}

#[test]
fn best_line_and_agent_text() {
    let dir = project();
    let root = dir.path();
    let cache = root.join("cache.idx");
    let mut shared = Shared::open(root, Some(cache.clone()));
    shared.ensure_fresh();
    assert!(cache.is_file(), "saved after the first walk");
    let hits = shared.index.search("send breakpoints", 2);
    let text = std::fs::read_to_string(root.join("src/debug.rs")).expect("read");
    let (line, shown, range) = best_line(&text, &hits[0], "breakpoints");
    assert_eq!(line, 0);
    assert_eq!(&shown[range], "breakpoints");
    let out = format_hits(root, &hits[..1], 2);
    assert!(out.starts_with("src/debug.rs:1-4 function `send_breakpoints`"));
    assert!(out.contains("    2\tfn send_breakpoints"));
    assert!(out.contains("…"));
    assert!(format_hits(root, &[], 2).starts_with("No matches"));
    write(root, "src/debug.rs", "fn renamed_thing() {}\n");
    shared.update_paths(&[root.join("src/debug.rs")]);
    assert!(!shared.index.is_dirty(), "saved again");
    let reopened = Shared::open(root, Some(cache));
    assert_eq!(reopened.index.search("renamed", 1)[0].path, "src/debug.rs");
}

#[test]
fn cache_file_is_outside_the_project() {
    let path = cache_file(Path::new("/work/my app")).expect("cache");
    assert!(!path.starts_with("/work/my app"));
    let name = path
        .file_name()
        .expect("name")
        .to_string_lossy()
        .to_string();
    assert!(name.starts_with("my_app-") && name.ends_with(".idx"));
    let temp = tempfile::tempdir().expect("tempdir");
    assert_eq!(
        cache_file(temp.path()),
        None,
        "temp projects stay in memory"
    );
}
