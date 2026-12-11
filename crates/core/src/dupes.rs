//! Duplicate file finder. Read-only: it only opens files to read them.
//!
//! Three passes, each cheaper than the next one, so most files are ruled out early:
//!   1. same size            (free: we already know every size from the scan)
//!   2. same first+last 64 KB (two small reads per file)
//!   3. same full content     (blake3 of the whole file, only for what survived)
//!
//! Note: APFS clones share their blocks on disk, so deleting one may free nothing.
//! macOS gives no cheap way to tell a clone from a real copy.

use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

const EDGE: u64 = 64 * 1024;

/// A set of files with identical content.
#[derive(Debug, Clone)]
pub struct DupGroup {
    pub size: u64,
    /// Oldest first: the first one is the "original" we suggest keeping.
    pub files: Vec<(PathBuf, Option<SystemTime>)>,
}

impl DupGroup {
    /// Bytes freed by keeping only one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64 - 1)
    }
}

/// Live counters for the UI.
#[derive(Debug, Default)]
pub struct DupProgress {
    pub hashed: AtomicU64,
    pub to_hash: AtomicU64,
    pub cancel: AtomicBool,
}

type Candidate = (PathBuf, u64, Option<SystemTime>);

/// Group `candidates` (path, size, modified) into sets of identical files.
/// Largest waste first.
pub fn find_duplicates(candidates: Vec<Candidate>, progress: &DupProgress) -> Vec<DupGroup> {
    // Pass 1: bucket by size. A size seen once can't have a twin.
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for c in candidates {
        by_size.entry(c.1).or_default().push(c);
    }
    let buckets: Vec<Vec<Candidate>> = by_size.into_values().filter(|v| v.len() > 1).collect();
    let total: u64 = buckets.iter().map(|b| b.len() as u64).sum();
    progress.to_hash.store(total, Ordering::Relaxed);

    let mut groups: Vec<DupGroup> = buckets
        .into_par_iter()
        .flat_map_iter(|bucket| {
            // Pass 2: first + last 64 KB.
            let quick = split_by(bucket, |p, size| edge_hash(p, size), progress, true);
            // Pass 3: full content, only for files bigger than the edges.
            quick
                .into_iter()
                .flat_map(|g| {
                    if g[0].1 <= 2 * EDGE {
                        vec![g] // the edges already covered the whole file
                    } else {
                        split_by(g, |p, _| full_hash(p), progress, false)
                    }
                })
                .collect::<Vec<_>>()
        })
        .map(|mut files| {
            files.sort_by_key(|f| f.2);
            DupGroup {
                size: files[0].1,
                files: files.into_iter().map(|(p, _, m)| (p, m)).collect(),
            }
        })
        .collect();
    groups.sort_by(|a, b| b.wasted().cmp(&a.wasted()));
    groups
}

/// Split one group by a content key, dropping files that end up alone.
fn split_by(
    files: Vec<Candidate>,
    key: impl Fn(&PathBuf, u64) -> Option<[u8; 32]>,
    progress: &DupProgress,
    count: bool,
) -> Vec<Vec<Candidate>> {
    let mut map: HashMap<[u8; 32], Vec<Candidate>> = HashMap::new();
    for f in files {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let k = key(&f.0, f.1);
        if count {
            progress.hashed.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(k) = k {
            map.entry(k).or_default().push(f);
        }
    }
    map.into_values().filter(|v| v.len() > 1).collect()
}

fn edge_hash(path: &PathBuf, size: u64) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; EDGE.min(size) as usize];
    f.read_exact(&mut buf).ok()?;
    h.update(&buf);
    if size > EDGE {
        let tail = EDGE.min(size - EDGE);
        f.seek(SeekFrom::End(-(tail as i64))).ok()?;
        buf.resize(tail as usize, 0);
        f.read_exact(&mut buf).ok()?;
        h.update(&buf);
    }
    Some(*h.finalize().as_bytes())
}

fn full_hash(path: &PathBuf) -> Option<[u8; 32]> {
    let f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    h.update_reader(f).ok()?;
    Some(*h.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_identical_files_only() {
        let dir = std::env::temp_dir().join(format!("maxsweep-dupes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        other[150_000] ^= 1; // same size, same edges, different middle
        let files = [("a.bin", &big), ("b.bin", &big), ("c.bin", &other)];
        let cands: Vec<Candidate> = files
            .iter()
            .map(|(n, d)| {
                let p = dir.join(n);
                std::fs::write(&p, d).unwrap();
                (p, d.len() as u64, None)
            })
            .collect();
        let groups = find_duplicates(cands, &DupProgress::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].files.len(), 2);
        assert_eq!(groups[0].wasted(), 300_000);
    }
}
