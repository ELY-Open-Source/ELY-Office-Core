use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use eoc_model::memory::{
    BlockKey, Category, Charge, Exceeded, Ledger, Limits, MemoryError, Priority, ProcessKind,
    Quota, Reclaim, Room, Stage, claim, collect, recycle, reserve, scratch, vector,
};
use eoc_model::{
    Crop, Document, Drawing, EditTarget, Model, ModelError, Object, ObjectId, Picture, PictureData,
    Shape, Snapshot, Typing,
};

fn limits(process: u64) -> Limits {
    Limits {
        process,
        high: process,
        low: process / 2,
        recovery_interval: Duration::ZERO,
        ..Limits::default()
    }
}

fn refused(quota: Quota, category: Category, limit: u64, before: u64, after: u64) -> MemoryError {
    MemoryError::Limit(Exceeded {
        quota,
        category,
        limit,
        before,
        after,
    })
}

/// A cache that records when it is asked to give its bytes back.
struct Cache {
    name: &'static str,
    held: Mutex<Option<Charge>>,
    log: Arc<Mutex<Vec<&'static str>>>,
    restored: AtomicUsize,
}

impl Cache {
    fn new(name: &'static str, held: Charge, log: &Arc<Mutex<Vec<&'static str>>>) -> Arc<Self> {
        Arc::new(Self {
            name,
            held: Mutex::new(Some(held)),
            log: Arc::clone(log),
            restored: AtomicUsize::new(0),
        })
    }

    fn weak(self: &Arc<Self>) -> Weak<dyn Reclaim> {
        let target: Arc<dyn Reclaim> = self.clone();
        Arc::downgrade(&target)
    }
}

impl Reclaim for Cache {
    fn reclaim(self: Arc<Self>) {
        self.log.lock().unwrap().push(self.name);
        self.held.lock().unwrap().take();
    }

    fn restore(self: Arc<Self>) {
        self.restored.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn every_quota_is_named_with_the_sizes_around_the_refused_request() {
    let ledger = Ledger::new(Limits {
        document: 600,
        task: 300,
        temporary_disk: 50,
        ..limits(1000)
    })
    .unwrap();
    let document = ledger.document();
    let task = ledger.task(Some(&document));
    let scope = task.scope(Priority::Ordinary);
    let first = scope.reserve(Category::Scratch, 250).unwrap();
    assert_eq!(
        scope.reserve(Category::Decode, 51).unwrap_err(),
        refused(Quota::Task, Category::Decode, 300, 250, 301)
    );
    let direct = document.scope(Priority::Ordinary);
    let second = direct.reserve(Category::Model, 350).unwrap();
    assert_eq!(
        direct.reserve(Category::Index, 1).unwrap_err(),
        refused(Quota::Document, Category::Index, 600, 600, 601)
    );
    let other = ledger.document().scope(Priority::Ordinary);
    assert_eq!(
        other.reserve(Category::Tiles, 401).unwrap_err(),
        refused(Quota::Process, Category::Tiles, 1000, 600, 1001)
    );
    // Disk space has its own quota and does not use up memory.
    let disk = other.reserve(Category::TemporaryDisk, 50).unwrap();
    assert_eq!(
        other.reserve(Category::TemporaryDisk, 1).unwrap_err(),
        refused(Quota::TemporaryDisk, Category::TemporaryDisk, 50, 50, 51)
    );
    let usage = ledger.usage();
    assert_eq!((usage.bytes, usage.temporary_disk), (600, 50));
    assert_eq!(usage.category(Category::Scratch), 250);
    assert_eq!(document.usage().unwrap().bytes, 600);
    assert_eq!(task.usage().unwrap().bytes, 250);
    drop((first, second, disk));
    assert_eq!(
        (ledger.usage().bytes, ledger.usage().temporary_disk),
        (0, 0)
    );
    assert_eq!(ledger.usage().peak, 600);
}

#[test]
fn sizes_are_checked_before_anything_is_reserved_or_allocated() {
    let ledger = Ledger::new(limits(1 << 20)).unwrap();
    let scope = ledger.document().scope(Priority::Ordinary);
    scope.enter(|| {
        assert_eq!(
            vector::<u64>(Category::Decode, usize::MAX).err(),
            Some(MemoryError::Overflow(Category::Decode))
        );
        let count = (1 << 20) / 8 + 1;
        assert_eq!(
            vector::<u64>(Category::Decode, count).err(),
            Some(refused(
                Quota::Process,
                Category::Decode,
                1 << 20,
                0,
                count as u64 * 8
            ))
        );
        assert_eq!(ledger.usage().peak, 0);
        let (data, charge) = vector::<u64>(Category::Decode, 100).unwrap();
        assert_eq!(charge.bytes(), data.capacity() as u64 * 8);
        assert_eq!(ledger.usage().category(Category::Decode), charge.bytes());
    });
    assert_eq!(ledger.usage().bytes, 0);
    // Without a scope the same call works and nothing is recorded.
    assert_eq!(vector::<u8>(Category::Decode, 8).unwrap().1.bytes(), 0);
    for bad in [
        Limits {
            low: 0,
            ..limits(8)
        },
        Limits {
            low: 9,
            ..limits(8)
        },
        Limits {
            reserved: 1,
            ..limits(8)
        },
        Limits {
            reserved: 9,
            ..limits(8)
        },
    ] {
        assert_eq!(Ledger::new(bad).err(), Some(MemoryError::InvalidLimits));
    }
}

#[test]
fn pressure_reclaims_in_order_and_recovery_steps_back_one_stage_at_a_time() {
    let ledger = Ledger::new(Limits {
        high: 900,
        low: 300,
        ..limits(1000)
    })
    .unwrap();
    let document = ledger.document();
    let scope = document.scope(Priority::Ordinary);
    let log = Arc::new(Mutex::new(Vec::new()));
    let cache = |name, stage| {
        let cache = Cache::new(name, scope.optional(Category::Tiles, 200).unwrap(), &log);
        ledger.on_pressure(stage, Some(&document), cache.weak());
        cache
    };
    // Registered out of order on purpose.
    let caches = cache("caches", Stage::RebuildableCaches);
    let textures = cache("textures", Stage::OffscreenTextures);
    let idle = cache("idle", Stage::IdleProcesses);
    assert!(ledger.allows_prefetch());
    let work = scope.reserve(Category::Scratch, 299).unwrap();
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(ledger.usage().pressure, None);
    let more = scope.reserve(Category::Scratch, 1).unwrap();
    assert_eq!(*log.lock().unwrap(), ["idle", "textures", "caches"]);
    // Still at the low watermark, so batches shrink and temporary storage is allowed too.
    assert_eq!(ledger.usage().pressure, Some(Stage::TemporaryStorage));
    assert_eq!(ledger.usage().bytes, 300);
    assert_eq!(ledger.batch(8), 4);
    assert!(scope.optional(Category::Fonts, 1).is_none());
    assert!(!ledger.allows_prefetch());
    drop(more);
    let steps: Vec<_> = (0..6).map(|_| ledger.pressure()).collect();
    assert_eq!(
        steps,
        [
            Some(Stage::SmallerBatches),
            Some(Stage::RebuildableCaches),
            Some(Stage::OffscreenTextures),
            Some(Stage::IdleProcesses),
            Some(Stage::StopPrefetch),
            None,
        ]
    );
    for cache in [&caches, &textures, &idle] {
        assert_eq!(cache.restored.load(Ordering::Relaxed), 1);
    }
    assert!(scope.optional(Category::Fonts, 1).is_some());
    drop(work);
}

#[test]
fn a_system_notice_reclaims_below_the_watermarks_and_holds_until_it_ends() {
    let ledger = Ledger::new(limits(1000)).unwrap();
    let document = ledger.document();
    let scope = document.scope(Priority::Ordinary);
    let log = Arc::default();
    let cache = Cache::new("cache", scope.optional(Category::Fonts, 10).unwrap(), &log);
    ledger.on_pressure(Stage::RebuildableCaches, None, cache.weak());
    ledger.set_system_pressure(true);
    assert_eq!(*log.lock().unwrap(), ["cache"]);
    assert_eq!(ledger.usage().bytes, 0);
    for _ in 0..3 {
        assert_eq!(ledger.pressure(), Some(Stage::SmallerBatches));
    }
    // New work is still accepted while the system is short of memory.
    drop(scope.reserve(Category::Model, 10).unwrap());
    ledger.set_system_pressure(false);
    while ledger.pressure().is_some() {}
    assert!(ledger.allows_prefetch());
}

#[test]
fn the_time_limit_stops_reclaimers_and_a_document_quota_spares_other_documents() {
    let log = Arc::default();
    let slow = Ledger::new(Limits {
        reclaim_timeout: Duration::ZERO,
        ..limits(100)
    })
    .unwrap();
    let scope = slow.document().scope(Priority::Ordinary);
    let cache = Cache::new("late", scope.optional(Category::Fonts, 60).unwrap(), &log);
    slow.on_pressure(Stage::RebuildableCaches, None, cache.weak());
    assert_eq!(
        scope.reserve(Category::Model, 41).unwrap_err(),
        refused(Quota::Process, Category::Model, 100, 60, 101)
    );
    assert!(log.lock().unwrap().is_empty());

    let ledger = Ledger::new(Limits {
        document: 100,
        ..limits(1000)
    })
    .unwrap();
    let (a, b) = (ledger.document(), ledger.document());
    let caches = [(&a, "a"), (&b, "b")].map(|(account, name)| {
        let scope = account.scope(Priority::Ordinary);
        let cache = Cache::new(name, scope.optional(Category::Fonts, 60).unwrap(), &log);
        ledger.on_pressure(Stage::RebuildableCaches, Some(account), cache.weak());
        cache
    });
    let kept = a.scope(Priority::Ordinary).reserve(Category::Model, 90);
    assert_eq!(kept.unwrap().bytes(), 90);
    assert_eq!(*log.lock().unwrap(), ["a"]);
    assert!(caches[1].held.lock().unwrap().is_some());
    // The process as a whole was never short, so no stage starts.
    assert_eq!(ledger.pressure(), None);
}

#[test]
fn reserved_bytes_serve_only_accepted_commits() {
    let ledger = Ledger::new(Limits {
        document: 80,
        reserved: 20,
        high: 80,
        low: 40,
        ..limits(100)
    })
    .unwrap();
    let document = ledger.document();
    let _full = document
        .scope(Priority::Ordinary)
        .reserve(Category::Model, 80)
        .unwrap();
    assert_eq!(
        document
            .scope(Priority::Ordinary)
            .reserve(Category::Scratch, 1)
            .unwrap_err(),
        refused(Quota::Document, Category::Scratch, 80, 80, 81)
    );
    let commit = document.scope(Priority::Essential);
    let saved = commit.reserve(Category::Scratch, 20).unwrap();
    assert!(commit.reserve(Category::Scratch, 1).is_err());
    drop(saved);
    assert_eq!(ledger.usage().bytes, 80);
}

#[test]
fn cancelled_and_closed_owners_keep_their_charge_until_the_bytes_return() {
    let ledger = Ledger::new(limits(100)).unwrap();
    let document = ledger.document();
    let task = ledger.task(Some(&document));
    let block = task.scope(Priority::Ordinary);
    let held = block.reserve(Category::Decode, 70).unwrap();
    task.cancel();
    drop((block, task));
    let usage = ledger.usage();
    let [left] = usage.tasks.as_slice() else {
        panic!("{usage:?}")
    };
    assert!(left.cancelled && left.closed);
    assert_eq!((left.bytes, left.document), (70, Some(document.id())));
    let next = ledger.document();
    let other = next.scope(Priority::Ordinary);
    assert_eq!(
        other.reserve(Category::Model, 31).unwrap_err(),
        refused(Quota::Process, Category::Model, 100, 70, 101)
    );
    document.close();
    assert!(document.usage().unwrap().closed);
    drop(held);
    let usage = ledger.usage();
    assert_eq!(
        (usage.bytes, usage.documents.len(), usage.tasks.len()),
        (0, 1, 0)
    );

    // A finished task leaves its results to the document.
    let document = ledger.document();
    let task = ledger.task(Some(&document));
    let result = task.scope(Priority::Ordinary).reserve(Category::Index, 5);
    task.finish();
    assert!(ledger.usage().tasks.is_empty());
    assert_eq!(document.usage().unwrap().bytes, 5);
    drop(result);
    assert_eq!(ledger.usage().bytes, 0);
}

#[test]
fn a_shared_block_is_counted_once_and_passes_to_the_next_holder() {
    let ledger = Ledger::new(limits(1000)).unwrap();
    let accounts = [ledger.document(), ledger.document()];
    let digest = [7; 32];
    let data: Arc<[u8]> = vec![1; 300].into();
    let [a, b] = [&accounts[0], &accounts[1]].map(|x| x.scope(Priority::Ordinary));
    let (first, held) = a.intern(Category::Fonts, digest, data.clone()).unwrap();
    let copy: Arc<[u8]> = vec![1; 300].into();
    let (second, other) = b.intern(Category::Fonts, digest, copy).unwrap();
    assert!(Arc::ptr_eq(&first, &second) && Arc::ptr_eq(&first, &data));
    let usage = ledger.usage();
    assert_eq!(usage.bytes, 300);
    assert_eq!(
        usage.blocks[0].holders,
        accounts.each_ref().map(|x| Some(x.id()))
    );
    let bytes = || accounts.each_ref().map(|x| x.usage().unwrap().bytes);
    assert_eq!(bytes(), [300, 0]);
    let again = held.clone();
    drop(held);
    assert_eq!(bytes(), [300, 0]);
    drop(again);
    assert_eq!(bytes(), [0, 300]);
    assert_eq!(ledger.usage().peak, 300);
    drop(other);
    assert_eq!(ledger.usage().bytes, 0);
    assert!(a.interned(digest).is_none());
    assert_ne!(BlockKey::of(&data), BlockKey::of(&data[1..]));
}

#[test]
fn a_task_reuses_scratch_within_its_retained_capacity_and_keeps_none_afterwards() {
    let ledger = Ledger::new(Limits {
        retained_scratch: 100,
        ..limits(1000)
    })
    .unwrap();
    let task = ledger.task(None);
    task.scope(Priority::Ordinary).enter(|| {
        let (data, charge) = scratch(Category::Decode, 100).unwrap();
        let address = data.as_ptr();
        recycle(data, charge);
        assert_eq!(ledger.usage().category(Category::Scratch), 100);
        let (data, charge) = scratch(Category::Decode, 60).unwrap();
        assert_eq!(data.as_ptr(), address);
        assert_eq!(ledger.usage().bytes, 100);
        recycle(data, charge);
        let (large, charge) = scratch(Category::Decode, 101).unwrap();
        assert_eq!(ledger.usage().bytes, 101);
        // The idle buffer was too small and is already gone. This one is too large to keep.
        recycle(large, charge);
        assert_eq!(ledger.usage().bytes, 0);
        let ((), claims) = collect(|| claim(Category::Decode, 40).unwrap());
        assert_eq!(ledger.usage().category(Category::Decode), 40);
        drop(claims);
        // Nobody collects this one, so it is only checked.
        claim(Category::Decode, 40).unwrap();
        assert_eq!(ledger.usage().category(Category::Decode), 0);
    });
    drop(task);
    assert_eq!(ledger.usage().bytes, 0);
    assert_eq!(reserve(Category::Scratch, 5).unwrap().bytes(), 0);
}

#[test]
fn a_host_sums_its_active_idle_and_batch_processes() {
    let ledger = Ledger::new(limits(100)).unwrap();
    let log = Arc::default();
    let idle = ledger.process(ProcessKind::Idle);
    idle.report(30);
    let pool = Cache::new("idle", Charge::default(), &log);
    ledger.on_pressure(Stage::IdleProcesses, None, pool.weak());
    let active = ledger.process(ProcessKind::Active);
    active.report(60);
    assert!(log.lock().unwrap().is_empty());
    let batch = ledger.process(ProcessKind::Batch);
    batch.report(10);
    assert_eq!(*log.lock().unwrap(), ["idle"]);
    let usage = ledger.usage();
    assert_eq!(usage.bytes, 100);
    assert_eq!(
        usage.processes,
        [
            (ProcessKind::Idle, 30),
            (ProcessKind::Active, 60),
            (ProcessKind::Batch, 10)
        ]
    );
    drop(idle);
    active.report(5);
    assert_eq!(ledger.usage().bytes, 15);
}

fn picture(bytes: &Arc<[u8]>) -> Object {
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1,
        height_emu: 1,
        shape: Shape::Picture(Picture {
            data: PictureData::new(Arc::clone(bytes), 1, 1).unwrap(),
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    })
}

fn paragraph(size: usize) -> Object {
    Object::Paragraph("x".repeat(size))
}

fn replace(doc: &Document, id: ObjectId, size: usize) -> Result<Snapshot, ModelError> {
    let version = doc.snapshot()?.version();
    doc.edit(version, |tx| tx.replace(id, paragraph(size)))
}

#[test]
fn current_history_and_reader_bytes_are_separate_and_undo_needs_no_room() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let id = model.insert(paragraph(1000))?;
    let doc = Document::new(model)?;
    let ledger = Ledger::default();
    let account = ledger.document();
    doc.set_account(&account)?;
    let base = ledger.usage().bytes;
    let reader = replace(&doc, id, 3000)?;
    let usage = account.usage().unwrap();
    assert_eq!(usage.category(Category::Model), base + 2000);
    let undo = usage.category(Category::Undo);
    assert!((1000..2000).contains(&undo), "{undo}");
    // No room at all: edits are refused, history still works in both directions.
    let full = ledger.usage().bytes;
    ledger.set_limits(Limits {
        process: full,
        high: full,
        ..limits(full)
    })?;
    let before = doc.snapshot()?;
    let Err(ModelError::Memory(MemoryError::Limit(error))) = replace(&doc, id, 9000) else {
        panic!("the edit was accepted")
    };
    assert_eq!((error.quota, error.before), (Quota::Process, full));
    assert!(error.after > full + 9000);
    assert_eq!(doc.snapshot()?.version(), before.version());
    assert_eq!(doc.snapshot()?.model().object(id)?, &paragraph(3000));
    let undone = doc.undo(before.version())?;
    assert_eq!(undone.model().object(id)?, &paragraph(1000));
    assert_eq!(ledger.usage().bytes, full);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.model().object(id)?, &paragraph(3000));
    ledger.set_limits(Limits::default())?;
    // A new edit discards redo, but the reader still holds what it was given.
    let undone = doc.undo(redone.version())?;
    drop((redone, before));
    doc.edit(undone.version(), |tx| tx.replace(id, paragraph(10)))?;
    let kept = account.usage().unwrap().category(Category::Snapshot);
    assert!(kept >= 3000, "{kept}");
    assert_eq!(reader.model().object(id)?, &paragraph(3000));
    drop(reader);
    assert_eq!(account.usage().unwrap().category(Category::Snapshot), 0);
    Ok(())
}

#[test]
fn incremental_accounts_match_a_fresh_count_after_mixed_edits() -> Result<(), ModelError> {
    let image: Arc<[u8]> = vec![9; 5000].into();
    let mut model = Model::default();
    let ids = [model.insert(paragraph(50))?, model.insert(paragraph(70))?];
    let doc = Document::new(model)?;
    let ledger = Ledger::default();
    let account = ledger.document();
    doc.set_account(&account)?;
    let check = || -> Result<(), ModelError> {
        // A block that only history still uses stays listed, so compare it on its own.
        let tree = |ledger: &Ledger| {
            let usage = ledger.usage();
            let blocks: u64 = usage.blocks.iter().map(|b| b.bytes).sum();
            usage.category(Category::Model) - blocks
        };
        let fresh = Ledger::default();
        let copy = Document::new(rebuild(&doc.snapshot()?)?)?;
        copy.set_account(&fresh.document())?;
        assert_eq!(tree(&ledger), tree(&fresh));
        Ok(())
    };
    let mut typing = Typing::default();
    let target = EditTarget::Object(ids[0]);
    for (step, letter) in ["a", "b", "c", "d"].into_iter().enumerate() {
        let version = doc.snapshot()?.version();
        doc.type_utf8(version, target, 50 + step, letter, &mut typing)?;
        check()?;
    }
    for _ in 0..2 {
        let version = doc.snapshot()?.version();
        doc.edit(version, |tx| tx.insert(picture(&image)).map(drop))?;
        check()?;
    }
    // Two pictures and their history share one allocation.
    assert_eq!(ledger.usage().blocks.len(), 1);
    assert_eq!(ledger.usage().blocks[0].bytes, 5000);
    let version = doc.snapshot()?.version();
    doc.edit(version, |tx| tx.remove(ids[1]).map(drop))?;
    check()?;
    for undo in [true, true, true, false, false, true, true, true] {
        let version = doc.snapshot()?.version();
        if undo {
            doc.undo(version)?;
        } else {
            doc.redo(version)?;
        }
        check()?;
    }
    replace(&doc, ids[0], 1)?;
    check()?;
    assert!(ledger.usage().blocks.is_empty());
    account.close();
    drop(doc);
    assert_eq!(ledger.usage().bytes, 0);
    assert!(ledger.usage().documents.is_empty());
    Ok(())
}

fn rebuild(snapshot: &Snapshot) -> Result<Model, ModelError> {
    let mut model = Model::default();
    for &id in snapshot.model().order() {
        model.insert(snapshot.model().object(id)?.clone())?;
    }
    Ok(model)
}

#[test]
fn a_reader_keeps_the_charge_after_the_document_closes() -> Result<(), ModelError> {
    let ledger = Ledger::default();
    let mut model = Model::default();
    let image: Arc<[u8]> = vec![1; 4096].into();
    let id = model.insert(picture(&image))?;
    let shared = model.object(id)?.clone();
    let accounts = [ledger.document(), ledger.document()];
    let first = Document::new(model)?;
    first.set_account(&accounts[0])?;
    let mut model = Model::default();
    model.insert(shared)?;
    let second = Document::new(model)?;
    second.set_account(&accounts[1])?;
    let holders = |n: usize| ledger.usage().blocks[n].holders.clone();
    assert_eq!(holders(0), accounts.each_ref().map(|x| Some(x.id())));
    let reader = first.snapshot()?;
    accounts[0].close();
    drop(first);
    assert!(accounts[0].usage().unwrap().closed);
    assert_eq!(holders(0).len(), 2);
    drop(reader);
    assert_eq!(accounts[0].usage(), None);
    assert_eq!(holders(0), [Some(accounts[1].id())]);
    assert_eq!(accounts[1].usage().unwrap().bytes, ledger.usage().bytes);
    drop(second);
    assert_eq!(ledger.usage().bytes, 0);
    Ok(())
}

#[test]
fn a_nested_task_counts_toward_its_parent_until_it_hands_over() {
    let ledger = Ledger::new(Limits {
        task: 100,
        ..limits(1000)
    })
    .unwrap();
    let document = ledger.document();
    let outer = ledger.task(None);
    let result = outer.scope(Priority::Ordinary).enter(|| {
        let own = reserve(Category::Scratch, 40).unwrap();
        let inner = ledger.task(Some(&document));
        let scope = inner.scope(Priority::Ordinary);
        let result = scope.reserve(Category::Model, 60).unwrap();
        assert_eq!(outer.usage().unwrap().bytes, 100);
        assert_eq!(
            scope.reserve(Category::Model, 1).unwrap_err(),
            refused(Quota::Task, Category::Model, 100, 100, 101)
        );
        inner.finish();
        assert_eq!(outer.usage().unwrap().bytes, 40);
        drop(own);
        result
    });
    let usage = outer.usage().unwrap();
    assert_eq!((usage.bytes, usage.peak), (0, 100));
    assert_eq!(document.usage().unwrap().bytes, 60);
    drop(result);
    assert_eq!(ledger.usage().bytes, 0);
    // A task on another ledger is not a parent.
    let other = Ledger::default();
    let _held = outer
        .scope(Priority::Ordinary)
        .enter(|| other.task(None).scope(Priority::Ordinary))
        .reserve(Category::Scratch, 500)
        .unwrap();
    assert_eq!(outer.usage().unwrap().bytes, 0);
}

#[test]
fn a_clone_pays_for_its_copy_and_one_allocation_is_never_counted_twice() {
    let ledger = Ledger::new(limits(1000)).unwrap();
    let scope = ledger.scope(Priority::Ordinary);
    let room = Room(scope.reserve(Category::Tiles, 100).unwrap());
    let copy = room.clone();
    assert_eq!(ledger.usage().bytes, 200);
    drop(room);
    assert_eq!(ledger.usage().bytes, 100);
    drop(copy);
    let data: Arc<[u8]> = vec![3; 50].into();
    let first = scope.enter(|| eoc_model::memory::hold(Category::SharedMemory, &data));
    let document = ledger.document();
    let owner = document.scope(Priority::Ordinary);
    let (same, second) = owner
        .intern(Category::Fonts, [1; 32], data.clone())
        .unwrap();
    assert!(Arc::ptr_eq(&same, &data));
    let usage = ledger.usage();
    assert_eq!((usage.bytes, usage.blocks.len()), (50, 1));
    drop(first);
    assert_eq!(document.usage().unwrap().bytes, 50);
    drop(second);
    assert_eq!(ledger.usage().bytes, 0);
}
