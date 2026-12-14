//! The index on disk: a small binary file (varints) with the vocabulary,
//! the files and their chunks' term frequencies. Postings are rebuilt on
//! load. A file of another version or root is ignored.

use std::path::Path;

use crate::index::{ChunkEntry, FileEntry, Index};

const MAGIC: &[u8; 4] = b"FIDX";
const VERSION: u64 = 1;

pub fn save(index: &Index, path: &Path) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(1 << 16);
    out.extend_from_slice(MAGIC);
    put(&mut out, VERSION);
    put_str(&mut out, &index.root.to_string_lossy());
    put(&mut out, index.vocab.len() as u64);
    for term in &index.vocab {
        put_str(&mut out, term);
    }
    put(&mut out, index.files.len() as u64);
    for (rel, file) in &index.files {
        put_str(&mut out, rel);
        put(&mut out, file.mtime);
        put(&mut out, file.size);
        let chunks: Vec<&ChunkEntry> = file
            .chunks
            .iter()
            .filter_map(|id| index.chunks.get(*id as usize)?.as_ref())
            .collect();
        put(&mut out, chunks.len() as u64);
        for chunk in chunks {
            put(&mut out, u64::from(chunk.start));
            put(&mut out, u64::from(chunk.end));
            put_str(&mut out, &chunk.kind);
            put_str(&mut out, chunk.symbol.as_deref().unwrap_or(""));
            put(&mut out, chunk.terms.len() as u64);
            for (term, tf) in &chunk.terms {
                put(&mut out, u64::from(*term));
                put(&mut out, u64::from(*tf));
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, path)
}

/// The index saved at `path` for `root`, if it is readable and current.
pub fn load(path: &Path, root: &Path) -> Option<Index> {
    let bytes = std::fs::read(path).ok()?;
    let mut r = Reader {
        bytes: &bytes,
        at: 0,
    };
    if r.take(4)? != MAGIC || r.num()? != VERSION {
        return None;
    }
    if r.string()? != root.to_string_lossy() {
        return None;
    }
    let mut index = Index::new(root);
    let vocab = r.num()? as usize;
    for _ in 0..vocab {
        let term = r.string()?;
        index.term_id(term);
    }
    let files = r.num()? as usize;
    for _ in 0..files {
        let rel = r.string()?;
        let mtime = r.num()?;
        let size = r.num()?;
        let count = r.num()? as usize;
        let mut ids = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            let start = r.num()? as u32;
            let end = r.num()? as u32;
            let kind = r.string()?;
            let symbol = Some(r.string()?).filter(|s| !s.is_empty());
            let n = r.num()? as usize;
            let mut terms = Vec::with_capacity(n.min(4096));
            for _ in 0..n {
                let term = r.num()? as u32;
                if term as usize >= vocab {
                    return None;
                }
                terms.push((term, r.num()? as u16));
            }
            ids.push(index.insert_chunk(ChunkEntry {
                file: rel.clone(),
                start,
                end,
                symbol,
                kind,
                len: terms.iter().map(|(_, tf)| u32::from(*tf)).sum(),
                terms,
            }));
        }
        index.files.insert(
            rel,
            FileEntry {
                mtime,
                size,
                chunks: ids,
            },
        );
    }
    Some(index)
}

fn put(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn num(&mut self) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }

    fn string(&mut self) -> Option<String> {
        let len = self.num()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}
