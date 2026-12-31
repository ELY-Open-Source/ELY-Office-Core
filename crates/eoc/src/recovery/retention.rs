use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::time::Duration;

use super::blocks::Index;
use super::format::Manifest;
use super::{Fault, PACKS, POINT, POINTS, READERS, files, reader, try_lock};
use crate::storage::durable;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Points kept for one branch.
    pub points: usize,
    pub age: Duration,
    /// Bytes one branch may occupy on disk.
    pub bytes: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            points: 20,
            age: Duration::from_secs(7 * 24 * 3600),
            bytes: None,
        }
    }
}

impl Limits {
    pub(super) fn expired(&self, created_ms: u64, wall_ms: u64) -> bool {
        u128::from(wall_ms.saturating_sub(created_ms)) > self.age.as_millis()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Retention {
    pub removed_points: usize,
    pub removed_packs: usize,
    pub rewritten_packs: usize,
    /// A reader still uses an older point. The next write tries again.
    pub postponed: bool,
    pub failure: Option<io::ErrorKind>,
}

/// Remove expired and surplus points older than `keep`, then every block nobody lists any more.
pub(super) fn apply(
    directory: &Path,
    limits: &Limits,
    wall_ms: u64,
    keep: u64,
) -> io::Result<Retention> {
    let mut report = Retention::default();
    let Some(_readers) = try_lock(&directory.join(READERS))? else {
        report.postponed = true;
        return Ok(report);
    };
    let points = directory.join(POINTS);
    let packs = directory.join(PACKS);
    let mut index = Index::scan(&packs)?;
    let mut kept = Vec::new();
    let mut manifest_bytes = 0;
    let numbers = reader::points(directory)?;
    let surplus = numbers.len().saturating_sub(limits.points.max(1));
    for (position, &sequence) in numbers.iter().enumerate() {
        let path = points.join(format!("{sequence:016x}.{POINT}"));
        let loaded = Manifest::load(&path);
        if let Err(Fault::Unsupported { .. } | Fault::Io(_)) = loaded {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let drop_it = sequence < keep
            && match &loaded {
                Ok((manifest, _)) => {
                    position < surplus || limits.expired(manifest.created_ms, wall_ms)
                }
                Err(_) => true,
            };
        if drop_it {
            files::remove(&path)?;
            report.removed_points += 1;
        } else if let Ok((manifest, _)) = loaded {
            manifest_bytes += std::fs::metadata(&path)?.len();
            kept.push((path, manifest));
        }
    }
    loop {
        durable::directory(&points)?;
        let live: HashSet<_> = kept
            .iter()
            .flat_map(|(_, manifest)| manifest.blocks.iter().copied())
            .collect();
        let over = |index: &Index, manifests: u64| {
            limits
                .bytes
                .is_some_and(|limit| index.bytes() + manifests > limit)
        };
        let (removed, rewritten) = index.collect(&packs, &live, over(&index, manifest_bytes))?;
        report.removed_packs += removed;
        report.rewritten_packs += rewritten;
        if !over(&index, manifest_bytes) || kept.first().is_none_or(|(_, m)| m.sequence >= keep) {
            return Ok(report);
        }
        let (path, _) = kept.remove(0);
        manifest_bytes -= std::fs::metadata(&path)?.len();
        files::remove(&path)?;
        report.removed_points += 1;
    }
}
