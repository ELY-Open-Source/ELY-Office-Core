use std::io;
use std::path::{Path, PathBuf};

use eoc_io::Package;
use eoc_io::recovery::{KeyWrap, Vault};

use super::blocks::{Index, RAW_LIMIT, numbered};
use super::format::{self, BlockId, Manifest, SaveIntent, Saves, Table};
use super::log::Step;
use super::{
    BRANCH, Branch, BranchId, BranchState, Error, Fault, Listed, OWNER, PACKS, POINT, POINTS,
    PointRef, READERS, SAVES, Store, close_branch, closed, files, remove_closed, try_lock,
};
use crate::model::memory::{self, Category, Charge, Priority};
use crate::model::{CellAddress, DocumentId, Model, ModelError, Object};
use crate::show::session::{Checkpoint, CheckpointError};
use crate::storage::{Held, Lookup, OperationId, Resolution, Storage};
use crate::tasks::on_disk;
use crate::{EditTarget, FileError, Fingerprint, Position, SelectMode, Session, View};

/// What the host still knows about a lost document, kept outside the process that was lost.
#[derive(Clone, Copy)]
pub struct Evidence<'a> {
    /// The last revision the lost process confirmed. `None` when the host itself was lost.
    pub last_revision: Option<u64>,
    /// See `Storage::resolution`. `None` leaves the decision to the fingerprints.
    pub outcome: &'a dyn Fn(OperationId) -> Option<Resolution>,
    /// The content now at a path, or `None` when nothing is there.
    pub observe: &'a dyn Fn(&Path) -> io::Result<Option<Fingerprint>>,
    /// The result of `Store::branches`, used to find competing versions of the same file.
    pub branches: &'a [Listed],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PointInfo {
    pub point: PointRef,
    /// Milliseconds since the Unix epoch.
    pub created_ms: u64,
    pub revision: u64,
    pub calculation: u64,
    /// The save point when this version was captured.
    pub saved_revision: u64,
    /// The document had undo or redo steps. They are not part of a recovery point.
    pub had_history: bool,
    /// An imported file was stored in a current format.
    pub converted: bool,
    /// Text was being entered that had not been committed. It is not part of a recovery point.
    pub typing: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DamagedPoint {
    pub sequence: u64,
    pub revision: Option<u64>,
    pub fault: Fault,
}

/// Edits that no valid point and no save holds. `last` is `None` when their end is not known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Uncovered {
    pub first: u64,
    pub last: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    CommitUnknown,
    TargetReplaced,
    TargetMissing,
    TargetUnreadable(io::ErrorKind),
    /// Another branch of the same file also has undecided content.
    Branched(BranchId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// The file holds this version or a later one of the same branch.
    Saved,
    /// Open the point as a new document without a path.
    Recover,
    /// Open the point as a new document and leave the other version alone as well.
    KeepBoth(Vec<Reason>),
    /// There were points, but none of them can be read.
    Lost,
    Empty,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Finding {
    pub verdict: Verdict,
    pub point: Option<PointInfo>,
    pub saved_revision: Option<u64>,
    pub target: Option<PathBuf>,
    pub uncovered: Option<Uncovered>,
    pub damaged: Vec<DamagedPoint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CursorScope {
    Restored,
    /// Nothing was selected when the point was captured.
    NotRecorded,
    /// The recorded position no longer fits the rebuilt content.
    Unavailable,
}

pub struct Restored {
    pub document: DocumentId,
    pub point: PointInfo,
    pub cursor: CursorScope,
    /// Stored results whose cell no longer holds a formula.
    pub skipped_results: usize,
    /// Progress of a show that was running, for `Show::restore`.
    pub show: Option<Result<Checkpoint, CheckpointError>>,
    ranges: RecordedSelection,
}

/// Selected objects, or text with its fixed and its moving end.
pub(crate) type RecordedSelection = Vec<(EditTarget, Option<(usize, usize)>)>;

/// A document rebuilt from the content of a point alone.
pub struct Rebuilt {
    pub document: DocumentId,
    /// Stored results whose cell no longer holds a formula.
    pub skipped_results: usize,
    pub(super) cursor: CursorScope,
    pub(super) show: Vec<u8>,
    pub(super) ranges: RecordedSelection,
}

/// A branch held for reading. The last holder removes its files once it has been decided.
pub struct Recovery {
    store: Store,
    directory: PathBuf,
    branch: Branch,
    wrap: Option<KeyWrap>,
    saves: Saves,
    index: Index,
    finding: Finding,
    owner: Option<Held>,
    readers: Option<Held>,
}

pub(super) fn points(directory: &Path) -> io::Result<Vec<u64>> {
    numbered(&directory.join(POINTS), POINT)
}

fn load(directory: &Path, sequence: u64) -> Result<(Manifest, Vec<u8>), Fault> {
    let path = directory
        .join(POINTS)
        .join(format!("{sequence:016x}.{POINT}"));
    let (manifest, table) = Manifest::load(&path)?;
    if manifest.sequence != sequence {
        return Err(Fault::Damaged);
    }
    Ok((manifest, table))
}

/// Check that the manifest and every block it lists are present and intact.
pub(super) fn verify(
    directory: &Path,
    index: &Index,
    sequence: u64,
) -> Result<Manifest, (Option<u64>, Fault)> {
    let (manifest, _) = load(directory, sequence).map_err(|fault| (None, fault))?;
    let packs = directory.join(PACKS);
    for block in &manifest.blocks {
        if let Err(fault) = index.load(&packs, block) {
            return Err((Some(manifest.revision), fault));
        }
    }
    Ok(manifest)
}

fn settle(save: &SaveIntent, evidence: &Evidence<'_>) -> Resolution {
    if let Some(known) = (evidence.outcome)(save.operation)
        && known != Resolution::Unknown
    {
        return known;
    }
    match (evidence.observe)(&save.path) {
        Ok(Some(found)) if found == save.after => Resolution::Committed,
        Ok(found) if found == save.before => Resolution::NotCommitted,
        _ => Resolution::Unknown,
    }
}

impl Storage {
    /// What the commit record says about a noted save. `None` when there is no record of it.
    pub fn resolution(&self, operation: OperationId) -> Option<Resolution> {
        match self.query(operation) {
            Ok(None) => None,
            Ok(Some(Lookup::Settled(settled))) => Some(settled.resolution),
            Ok(Some(Lookup::InProgress | Lookup::Damaged(_))) => Some(Resolution::Unknown),
            Err(error) => {
                eprintln!("stage=recovery_commit_record operation={operation} code={error:?}");
                Some(Resolution::Unknown)
            }
        }
    }
}

impl Store {
    /// Verify the points of one branch and compare them with its saves and its target.
    pub fn inspect(&self, id: BranchId, evidence: &Evidence<'_>) -> Result<Recovery, Error> {
        on_disk(|| self.examine(id, evidence))?
    }

    fn examine(&self, id: BranchId, evidence: &Evidence<'_>) -> Result<Recovery, Error> {
        let directory = self.directory(id);
        let fault = |error: io::Error| Error::Fault(error.into());
        if !directory.join(BRANCH).try_exists().map_err(fault)? {
            return Err(Error::NothingToRecover);
        }
        let readers = files::open_lock(&directory.join(READERS)).map_err(fault)?;
        readers.lock_shared().map_err(fault)?;
        let readers = Held::new(readers);
        if closed(&directory).map_err(fault)? {
            return Err(Error::NothingToRecover);
        }
        let (branch, wrap) = format::load_branch(&directory.join(BRANCH))?;
        if branch.id != id {
            return Err(Fault::Damaged.into());
        }
        let owner = try_lock(&directory.join(OWNER)).map_err(fault)?;
        let mut recovery = Recovery {
            store: self.clone(),
            saves: Saves::load(&directory.join(SAVES))?,
            index: Index::scan(&directory.join(PACKS)).map_err(fault)?,
            directory,
            branch,
            wrap,
            finding: Finding {
                verdict: Verdict::Empty,
                point: None,
                saved_revision: None,
                target: None,
                uncovered: None,
                damaged: Vec::new(),
            },
            owner,
            readers: Some(readers),
        };
        recovery.decide(evidence, None)?;
        Ok(recovery)
    }
}

/// Decode the streams of a table as a new document in `session`.
pub(super) fn rebuild(
    session: &mut Session<'_>,
    table: Table,
    credential: Option<&[u8]>,
    block: impl Fn(u32) -> Result<Vec<u8>, Error>,
) -> Result<Rebuilt, Error> {
    let load = |blocks: Vec<u32>| {
        let mut data = Vec::new();
        let mut room = Charge::default();
        for index in blocks {
            let raw = block(index)?;
            room.merge(memory::reserve(Category::Scratch, raw.len() as u64)?);
            data.try_reserve(raw.len())
                .map_err(|_| Error::File(FileError::Limit))?;
            data.extend_from_slice(&raw);
        }
        Ok::<_, Error>(data)
    };
    // Each stream is read only when the package takes it over and pays for it.
    let streams = table
        .streams
        .into_iter()
        .map(|(name, blocks)| Ok::<_, Error>((name, load(blocks)?)));
    let (account, recovered) = session.admit(|| {
        let work = || Package::restore_recovery(streams, credential);
        // Recovery may use the reserved bytes, like a commit.
        match memory::current() {
            Some(scope) => scope.with_priority(Priority::Essential).enter(work),
            None => work(),
        }
    })?;
    let snapshot = recovered.document.snapshot()?;
    let model = snapshot.model();
    let blocks: Vec<_> = model.walk().collect();
    // Points written before cells had blocks count the body only, and give offsets in the cell text.
    let old = blocks.len() != table.objects as usize;
    let order = if old { model.order() } else { &blocks };
    let recorded = !table.cursor.is_empty();
    let ranges: Option<Vec<_>> = (order.len() == table.objects as usize)
        .then(|| {
            table
                .cursor
                .iter()
                .map(|range| {
                    let id = *order.get(range.object as usize)?;
                    if let (true, Some((row, column))) = (old, range.cell)
                        && matches!(model.object(id), Ok(Object::Table(t)) if t.has_stories())
                    {
                        let cell = CellAddress {
                            table: id,
                            row,
                            column,
                        };
                        return in_story(model, cell, range.text);
                    }
                    let target = match range.cell {
                        Some((row, column)) => EditTarget::Cell(CellAddress {
                            table: id,
                            row,
                            column,
                        }),
                        None => EditTarget::Object(id),
                    };
                    target.check(snapshot.model()).ok()?;
                    let Some((anchor, focus)) = range.text else {
                        return Some((target, None));
                    };
                    let text = target.text(snapshot.model()).ok()?;
                    let anchor = usize::try_from(anchor).ok()?;
                    let focus = usize::try_from(focus).ok()?;
                    (text.is_char_boundary(anchor) && text.is_char_boundary(focus))
                        .then_some((target, Some((anchor, focus))))
                })
                .collect()
        })
        .flatten();
    let cursor = match &ranges {
        _ if !recorded => CursorScope::NotRecorded,
        Some(_) => CursorScope::Restored,
        None => CursorScope::Unavailable,
    };
    let document = session.attach(account, recovered.document, None, Some(recovered.package))?;
    Ok(Rebuilt {
        document,
        skipped_results: recovered.skipped_results,
        cursor,
        show: table.show,
        ranges: ranges.unwrap_or_default(),
    })
}

/// Finds an offset in the joined lines of a cell among the paragraphs made from them.
fn in_story(
    model: &Model,
    cell: CellAddress,
    text: Option<(u64, u64)>,
) -> Option<(EditTarget, Option<(usize, usize)>)> {
    let Some((anchor, focus)) = text else {
        let target = EditTarget::Cell(cell);
        return target.check(model).ok().map(|()| (target, None));
    };
    let anchor = usize::try_from(anchor).ok()?;
    let focus = usize::try_from(focus).ok()?;
    let mut start = 0;
    for &id in model.story(cell).ok()? {
        let Object::Paragraph(line) = model.object(id).ok()? else {
            continue;
        };
        let end = start + line.len();
        if (start..=end).contains(&anchor) && (start..=end).contains(&focus) {
            let (anchor, focus) = (anchor - start, focus - start);
            return (line.is_char_boundary(anchor) && line.is_char_boundary(focus))
                .then_some((EditTarget::Object(id), Some((anchor, focus))));
        }
        start = end + 1;
    }
    None
}

impl Recovery {
    pub fn branch(&self) -> &Branch {
        &self.branch
    }

    pub fn finding(&self) -> &Finding {
        &self.finding
    }

    pub(super) fn wrap(&self) -> Option<&KeyWrap> {
        self.wrap.as_ref()
    }

    /// Leave out the current point, whose content turned out to be unusable, and decide again.
    pub fn fall_back(&mut self, evidence: &Evidence<'_>) -> Result<&Finding, Error> {
        let point = self.finding.point.ok_or(Error::NothingToRecover)?;
        on_disk(|| self.decide(evidence, Some(point)))??;
        Ok(&self.finding)
    }

    fn decide(
        &mut self,
        evidence: &Evidence<'_>,
        rejected: Option<PointInfo>,
    ) -> Result<(), Error> {
        let mut damaged = std::mem::take(&mut self.finding.damaged);
        if let Some(point) = rejected {
            damaged.push(DamagedPoint {
                sequence: point.point.sequence,
                revision: Some(point.revision),
                fault: Fault::Damaged,
            });
        }
        let before = rejected.map_or(u64::MAX, |point| point.point.sequence);
        let mut newest = None;
        let numbers = points(&self.directory).map_err(|error| Error::Fault(error.into()))?;
        for sequence in numbers.into_iter().rev().filter(|&s| s < before) {
            match verify(&self.directory, &self.index, sequence) {
                Ok(manifest) => {
                    newest = Some(manifest);
                    break;
                }
                Err((revision, fault)) => {
                    eprintln!(
                        "stage=recovery_point_rejected branch={} sequence={sequence} code={fault:?}",
                        self.branch.id
                    );
                    damaged.push(DamagedPoint {
                        sequence,
                        revision,
                        fault,
                    });
                }
            }
        }
        let point = newest.map(|manifest| PointInfo {
            point: PointRef {
                branch: self.branch.id,
                sequence: manifest.sequence,
            },
            created_ms: manifest.created_ms,
            revision: manifest.revision,
            calculation: manifest.calculation,
            saved_revision: manifest.saved_revision,
            had_history: manifest.had_history,
            converted: manifest.converted,
            typing: manifest.typing,
        });

        let mut committed = self.saves.committed.clone();
        let mut unknown = None;
        for save in &self.saves.open {
            match settle(save, evidence) {
                Resolution::Committed => committed = Some(save.clone()),
                Resolution::NotCommitted => {}
                Resolution::Unknown => unknown = Some(save.clone()),
            }
        }
        let known = committed
            .as_ref()
            .map(|save| (&save.path, save.after))
            .or_else(|| {
                let origin = self.branch.origin.as_ref()?;
                Some((&origin.path, origin.fingerprint))
            });
        let mut reasons = Vec::new();
        if unknown.is_some() {
            reasons.push(Reason::CommitUnknown);
        } else if let Some((path, expected)) = known {
            match (evidence.observe)(path) {
                Ok(Some(found)) if found == expected => {}
                Ok(Some(_)) => reasons.push(Reason::TargetReplaced),
                Ok(None) => reasons.push(Reason::TargetMissing),
                Err(error) => reasons.push(Reason::TargetUnreadable(error.kind())),
            }
        }
        let target = unknown
            .as_ref()
            .map(|save| &save.path)
            .or(known.map(|(path, _)| path))
            .cloned();
        let saved = committed
            .as_ref()
            .map(|save| (save.revision, save.calculation));
        let covered = point
            .as_ref()
            .is_some_and(|p| saved >= Some((p.revision, p.calculation)));
        let verdict = match &point {
            None if damaged.is_empty() => Verdict::Empty,
            None => Verdict::Lost,
            Some(_) if covered && reasons.is_empty() => Verdict::Saved,
            Some(_) => {
                if let Some(target) = &target {
                    let rivals = self.rivals(target, evidence.branches)?;
                    reasons.extend(rivals.into_iter().map(Reason::Branched));
                }
                if reasons.is_empty() {
                    Verdict::Recover
                } else {
                    Verdict::KeepBoth(reasons)
                }
            }
        };
        let held = point
            .as_ref()
            .map(|p| p.revision)
            .max(saved.map(|(revision, _)| revision));
        let lost = damaged.iter().filter_map(|point| point.revision).max();
        let last = evidence.last_revision.max(lost);
        let uncovered = match (held, last) {
            (Some(held), Some(last)) if last <= held && evidence.last_revision.is_some() => None,
            (held, last) => Some(Uncovered {
                first: held.map_or(1, |revision| revision.saturating_add(1)),
                last: last.filter(|_| evidence.last_revision.is_some()),
            }),
        }
        .filter(|_| point.is_some() || !damaged.is_empty());
        eprintln!(
            "stage=recovery_decision branch={} verdict={verdict:?} revision={:?} saved={saved:?} damaged={}",
            self.branch.id,
            point.as_ref().map(|p| p.revision),
            damaged.len()
        );
        self.finding = Finding {
            verdict,
            point,
            saved_revision: saved.map(|(revision, _)| revision),
            target,
            uncovered,
            damaged,
        };
        Ok(())
    }

    fn rivals(&self, target: &Path, listed: &[Listed]) -> Result<Vec<BranchId>, Fault> {
        let mut rivals = Vec::new();
        for entry in listed {
            let (BranchState::Open(branch) | BranchState::Waiting(branch)) = &entry.state else {
                continue;
            };
            // A branch that continues this one is not a competing version.
            if entry.id != self.branch.id
                && entry.points > 0
                && entry.target.as_deref() == Some(target)
                && branch.parent.is_none_or(|p| p.branch != self.branch.id)
                && self.store.state(entry.id)?.is_some()
            {
                rivals.push(entry.id);
            }
        }
        Ok(rivals)
    }

    /// Rebuild the point as a new document in `session`. It has no path and counts as unsaved.
    pub fn restore(
        &self,
        session: &mut Session<'_>,
        credential: Option<&[u8]>,
    ) -> Result<Restored, Error> {
        let point = self.finding.point.ok_or(Error::NothingToRecover)?;
        let (vault, manifest, table) = session.on_slot(None, || {
            let vault = Vault::open(self.wrap.as_ref(), credential)?;
            let (manifest, table) = self.table(&vault)?;
            Ok::<_, Error>((vault, manifest, table))
        })??;
        let rebuilt = rebuild(session, table, credential, |block| {
            let id = manifest.blocks.get(block as usize).ok_or(Fault::Damaged)?;
            let raw = vault.unseal(id, &self.sealed(id)?, RAW_LIMIT)?;
            if vault.name(&raw) != *id {
                return Err(Error::Fault(Fault::Damaged));
            }
            Ok(raw)
        })?;
        eprintln!(
            "stage=recovery_restored branch={} sequence={} revision={} cursor={:?} skipped={}",
            self.branch.id,
            point.point.sequence,
            point.revision,
            rebuilt.cursor,
            rebuilt.skipped_results
        );
        Ok(Restored {
            document: rebuilt.document,
            point,
            cursor: rebuilt.cursor,
            skipped_results: rebuilt.skipped_results,
            show: (!rebuilt.show.is_empty()).then(|| Checkpoint::decode(&rebuilt.show)),
            ranges: rebuilt.ranges,
        })
    }

    /// The manifest of the chosen point with its unsealed table.
    pub(super) fn table(&self, vault: &Vault) -> Result<(Manifest, Table), Error> {
        let point = self.finding.point.ok_or(Error::NothingToRecover)?;
        let (manifest, sealed) = on_disk(|| load(&self.directory, point.point.sequence))??;
        let limit = manifest
            .blocks
            .len()
            .saturating_mul(1024)
            .saturating_add(64 * 1024 * 1024);
        let table = Table::decode(&vault.unseal(&manifest.context(), &sealed, limit)?)?;
        Ok((manifest, table))
    }

    pub(super) fn sealed(&self, id: &BlockId) -> Result<Vec<u8>, Error> {
        Ok(on_disk(|| {
            self.index.load(&self.directory.join(PACKS), id)
        })??)
    }

    fn close(mut self) -> Result<(), Error> {
        if self.owner.is_none() {
            return Err(Error::InUse);
        }
        close_branch(&self.directory).map_err(|error| Error::Io {
            step: Step::Close,
            kind: error.kind(),
        })?;
        self.owner = None;
        Ok(())
    }

    /// End a branch that needs no recovery.
    pub fn finish(self) -> Result<(), Error> {
        match self.finding.verdict {
            Verdict::Saved | Verdict::Empty => on_disk(|| self.close())?,
            _ => Err(Error::Unsaved {
                revision: self.finding.point.map_or(0, |point| point.revision),
            }),
        }
    }

    /// Give up the content on the user's explicit decision. It is not offered again.
    pub fn discard(self) -> Result<(), Error> {
        on_disk(|| self.close())?
    }
}

impl Drop for Recovery {
    fn drop(&mut self) {
        self.owner = None;
        self.readers = None;
        let removed = closed(&self.directory).and_then(|closed| {
            if closed {
                remove_closed(&self.directory)?;
            }
            Ok(())
        });
        if let Err(error) = removed
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "stage=recovery_release branch={} code={error:?}",
                self.branch.id
            );
        }
    }
}

impl Session<'_> {
    /// Put the recorded selection into a view of the restored document.
    pub fn restore_cursor(&self, view: &mut View, restored: &Restored) -> Result<(), ModelError> {
        if view.document() != restored.document {
            return Err(ModelError::WrongDocument);
        }
        self.select_recorded(view, &restored.ranges)
    }

    pub(crate) fn select_recorded(
        &self,
        view: &mut View,
        ranges: &RecordedSelection,
    ) -> Result<(), ModelError> {
        let version = self.document(view.document())?.snapshot()?.version();
        if ranges.iter().all(|(_, text)| text.is_none()) {
            let targets: Vec<_> = ranges.iter().map(|&(target, _)| target).collect();
            return self.select_targets(view, version, &targets);
        }
        for (index, &(target, text)) in ranges.iter().enumerate() {
            let (anchor, focus) = text.ok_or(ModelError::InvalidLocation)?;
            let mode = if index == 0 {
                SelectMode::Replace
            } else {
                SelectMode::Add
            };
            self.select_text(view, version, target, Position::Utf8(anchor), mode)?;
            if focus != anchor {
                let focus = Position::Utf8(focus);
                self.select_text(view, version, target, focus, SelectMode::Extend)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, Table as Grid};

    #[test]
    fn an_offset_in_the_old_cell_text_finds_its_paragraph() -> Result<(), ModelError> {
        let mut grid = Grid::new(1, 1).unwrap();
        let cell = Cell {
            text: "AB\n\n中C".into(),
            ..Cell::default()
        };
        grid.set(0, 0, cell).unwrap();
        let mut model = Model::default();
        let table = model.insert(Object::Table(grid))?;
        model.adopt_cells(table)?;
        let cell = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        let story = model.story(cell)?.to_vec();
        let found = |anchor, focus| in_story(&model, cell, Some((anchor, focus)));
        let at = |index: usize, anchor, focus| {
            Some((EditTarget::Object(story[index]), Some((anchor, focus))))
        };
        assert_eq!(found(0, 2), at(0, 0, 2));
        assert_eq!(found(3, 3), at(1, 0, 0));
        assert_eq!(found(8, 4), at(2, 4, 0));
        // Inside a character, across two paragraphs, and past the end.
        for (anchor, focus) in [(5, 5), (1, 4), (9, 9)] {
            assert_eq!(found(anchor, focus), None);
        }
        assert_eq!(
            in_story(&model, cell, None),
            Some((EditTarget::Cell(cell), None))
        );
        Ok(())
    }
}
