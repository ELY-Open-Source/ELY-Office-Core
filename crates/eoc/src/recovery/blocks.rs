use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::format::{BlockId, HEAD, Kind, check_head, head};
use super::{Fault, files};
use crate::storage::durable::{self, SlotFile};
use crate::tasks::disk;

const MIN: usize = 16 * 1024;
const MAX: usize = 256 * 1024;
// A cut every 64 KiB on average once the minimum is reached.
const MASK: u64 = 0xffff << 48;
pub(super) const RAW_LIMIT: usize = MAX;
/// Memory for one block, its sealed copy and the buffered pack file.
pub(super) const WRITE_BUFFER: u64 = (2 * MAX + PACK_BUFFER) as u64;
const PACK_BUFFER: usize = 1024 * 1024;
pub(super) const ENTRY: usize = 32 + 4 + 32;
const EXTENSION: &str = "pack";

const GEAR: [u64; 256] = {
    let mut table = [0; 256];
    let mut state = 0u64;
    let mut index = 0;
    while index < 256 {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        table[index] = z ^ (z >> 31);
        index += 1;
    }
    table
};

/// Split data where its content says so, which keeps blocks stable around an insertion.
pub(super) fn split(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let end = data.len().min(MAX);
        let mut hash = 0u64;
        let cut = (MIN.min(end)..end)
            .find(|&at| {
                hash = (hash << 1).wrapping_add(GEAR[data[at] as usize]);
                hash & MASK == 0
            })
            .map_or(end, |at| at + 1);
        let (block, rest) = data.split_at(cut);
        data = rest;
        Some(block)
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    pack: u64,
    offset: u64,
    len: u32,
}

pub(super) fn pack_path(directory: &Path, pack: u64) -> PathBuf {
    directory.join(format!("{pack:016x}.{EXTENSION}"))
}

/// Numbered files with one extension, in ascending order. Other names are ignored.
pub(super) fn numbered(directory: &Path, extension: &str) -> io::Result<Vec<u64>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == extension)
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && stem.len() == 16
            && let Ok(number) = u64::from_str_radix(stem, 16)
        {
            found.push(number);
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub(super) struct PackWriter {
    out: BufWriter<SlotFile>,
    temporary: PathBuf,
    path: PathBuf,
    pack: u64,
    pub len: u64,
    entries: Vec<(BlockId, Place)>,
}

impl PackWriter {
    pub fn create(directory: &Path, pack: u64) -> io::Result<Self> {
        let path = pack_path(directory, pack);
        let temporary = path.with_extension("tmp");
        let file = disk(|| {
            files::remove(&temporary)?;
            files::create_file(&temporary)
        })?;
        let mut out = BufWriter::with_capacity(PACK_BUFFER, SlotFile(file));
        out.write_all(&head(Kind::Pack))?;
        Ok(Self {
            out,
            temporary,
            path,
            pack,
            len: HEAD as u64,
            entries: Vec::new(),
        })
    }

    pub fn append(&mut self, id: BlockId, sealed: &[u8]) -> io::Result<()> {
        let len = u32::try_from(sealed.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
        self.out.write_all(&id)?;
        self.out.write_all(&len.to_le_bytes())?;
        self.out.write_all(&Sha256::digest(sealed))?;
        self.out.write_all(sealed)?;
        let offset = self.len + ENTRY as u64;
        self.entries.push((
            id,
            Place {
                pack: self.pack,
                offset,
                len,
            },
        ));
        self.len = offset + u64::from(len);
        Ok(())
    }

    /// Flush and read back every block, then give the pack its final name.
    pub fn publish(self, index: &mut Index) -> io::Result<()> {
        disk(|| self.settle(index))
    }

    fn settle(self, index: &mut Index) -> io::Result<()> {
        let Self {
            mut out,
            temporary,
            path,
            pack,
            len,
            entries,
        } = self;
        let written = out
            .flush()
            .and_then(|()| durable::flush(&out.get_ref().0))
            .and_then(|()| {
                drop(out);
                let mut file = File::open(&temporary)?;
                if entries
                    .iter()
                    .any(|(id, place)| read(&mut file, id, *place).is_err())
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                drop(file);
                files::publish(&temporary, &path)
            });
        if let Err(error) = written {
            files::remove(&temporary)?;
            return Err(error);
        }
        index.packs.insert(pack, len);
        for (id, place) in entries {
            index.blocks.entry(id).or_default().push(place);
        }
        Ok(())
    }

    pub fn discard(self) -> io::Result<()> {
        let temporary = self.temporary.clone();
        disk(|| {
            drop(self);
            files::remove(&temporary)
        })
    }
}

fn read(file: &mut File, id: &BlockId, place: Place) -> Result<Vec<u8>, Fault> {
    file.seek(SeekFrom::Start(place.offset - ENTRY as u64))?;
    let mut entry = [0; ENTRY];
    file.read_exact(&mut entry)?;
    let mut data = vec![0; place.len as usize];
    file.read_exact(&mut data)?;
    if entry[..32] != id[..]
        || entry[32..36] != place.len.to_le_bytes()
        || entry[36..] != Sha256::digest(&data)[..]
    {
        return Err(Fault::Damaged);
    }
    Ok(data)
}

/// Where every stored block is. Packs name their own blocks, so moving one needs no new manifest.
#[derive(Default)]
pub(super) struct Index {
    blocks: HashMap<BlockId, Vec<Place>>,
    packs: BTreeMap<u64, u64>,
}

impl Index {
    pub fn scan(directory: &Path) -> io::Result<Self> {
        let mut index = Self::default();
        for pack in numbered(directory, EXTENSION)? {
            let path = pack_path(directory, pack);
            index.packs.insert(pack, fs::metadata(&path)?.len());
            if let Err(fault) = index.scan_pack(&path, pack) {
                eprintln!("stage=recovery_pack pack={pack} code={fault:?}");
            }
        }
        Ok(index)
    }

    fn scan_pack(&mut self, path: &Path, pack: u64) -> Result<(), Fault> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut file = BufReader::new(file);
        let mut start = [0; HEAD];
        file.read_exact(&mut start)?;
        check_head(&start, Kind::Pack)?;
        let mut at = HEAD as u64;
        while at < size {
            let mut entry = [0; ENTRY];
            file.read_exact(&mut entry)?;
            let id: BlockId = entry[..32].try_into().map_err(|_| Fault::Damaged)?;
            let len = u32::from_le_bytes(entry[32..36].try_into().map_err(|_| Fault::Damaged)?);
            let offset = at + ENTRY as u64;
            at = offset + u64::from(len);
            if at > size {
                return Err(Fault::Damaged);
            }
            self.blocks
                .entry(id)
                .or_default()
                .push(Place { pack, offset, len });
            file.seek_relative(i64::from(len))?;
        }
        Ok(())
    }

    pub fn contains(&self, id: &BlockId) -> bool {
        self.blocks.contains_key(id)
    }

    pub fn bytes(&self) -> u64 {
        self.packs.values().sum()
    }

    pub fn next_pack(&self) -> u64 {
        self.packs.last_key_value().map_or(1, |(&pack, _)| pack + 1)
    }

    /// Bytes these blocks need once everything else has been collected.
    pub fn bytes_for(&self, blocks: &[BlockId]) -> u64 {
        blocks
            .iter()
            .filter_map(|id| self.blocks.get(id)?.first())
            .map(|place| u64::from(place.len) + ENTRY as u64)
            .sum()
    }

    /// Forget packs that no longer have the size they were published with.
    pub fn drop_missing(&mut self, directory: &Path) {
        let lost: HashSet<u64> = self
            .packs
            .iter()
            .filter(|&(&pack, &len)| {
                fs::metadata(pack_path(directory, pack))
                    .map(|m| m.len())
                    .ok()
                    != Some(len)
            })
            .map(|(&pack, _)| pack)
            .collect();
        if lost.is_empty() {
            return;
        }
        eprintln!("stage=recovery_packs_lost count={}", lost.len());
        self.packs.retain(|pack, _| !lost.contains(pack));
        self.blocks.retain(|_, places| {
            places.retain(|place| !lost.contains(&place.pack));
            !places.is_empty()
        });
    }

    pub fn load(&self, directory: &Path, id: &BlockId) -> Result<Vec<u8>, Fault> {
        let mut fault = Fault::Missing;
        for &place in self.blocks.get(id).into_iter().flatten() {
            let opened = File::open(pack_path(directory, place.pack)).map_err(Fault::from);
            match opened.and_then(|mut file| read(&mut file, id, place)) {
                Ok(data) => return Ok(data),
                Err(found) => fault = found,
            }
        }
        Err(fault)
    }

    /// Delete packs without live blocks and rewrite those that are mostly dead.
    pub fn collect(
        &mut self,
        directory: &Path,
        live: &HashSet<BlockId>,
        tight: bool,
    ) -> io::Result<(usize, usize)> {
        let mut used = BTreeMap::<u64, Vec<BlockId>>::new();
        let mut size = BTreeMap::<u64, u64>::new();
        for id in live {
            if let Some(place) = self.blocks.get(id).and_then(|places| places.first()) {
                used.entry(place.pack).or_default().push(*id);
                *size.entry(place.pack).or_default() += u64::from(place.len) + ENTRY as u64;
            }
        }
        let mut removed = Vec::new();
        let mut moved = Vec::new();
        for (&pack, &len) in &self.packs {
            let kept = size.get(&pack).copied().unwrap_or_default();
            let dead = len.saturating_sub(kept + HEAD as u64);
            if kept == 0 {
                removed.push(pack);
            } else if dead > kept || tight && dead > 0 {
                moved.push(pack);
            }
        }
        if !moved.is_empty() {
            let mut out = PackWriter::create(directory, self.next_pack())?;
            let copied = moved
                .iter()
                .flat_map(|pack| &used[pack])
                .try_for_each(|id| {
                    let data = self
                        .load(directory, id)
                        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
                    out.append(*id, &data)
                });
            if let Err(error) = copied {
                out.discard()?;
                return Err(error);
            }
            out.publish(self)?;
        }
        let counts = (removed.len(), moved.len());
        for pack in removed.into_iter().chain(moved) {
            files::remove(&pack_path(directory, pack))?;
            self.packs.remove(&pack);
        }
        let packs = &self.packs;
        self.blocks.retain(|_, places| {
            places.retain(|place| packs.contains_key(&place.pack));
            !places.is_empty()
        });
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_insertion_changes_only_the_blocks_around_it() {
        let mut seed = 7u64;
        let mut data: Vec<u8> = (0..4 * 1024 * 1024)
            .map(|_| {
                seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                (seed >> 56) as u8
            })
            .collect();
        let before: Vec<Vec<u8>> = split(&data).map(<[u8]>::to_vec).collect();
        assert_eq!(before.concat(), data);
        assert!(before.iter().all(|block| block.len() <= MAX));
        assert!((30..=130).contains(&before.len()), "{}", before.len());
        data.splice(2_000_000..2_000_000, *b"inserted");
        let known: HashSet<&[u8]> = before.iter().map(Vec::as_slice).collect();
        let fresh = split(&data).filter(|block| !known.contains(block)).count();
        assert!((1..=3).contains(&fresh), "{fresh}");
        assert_eq!(split(b"").count(), 0);
        assert_eq!(split(b"1").collect::<Vec<_>>(), [b"1"]);
    }
}
