use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use eoc_model::{
    AnimationEffect, BatchEdit, CalculatedValue, Calculation, CellAddress, CellValue, Document,
    Drawing, EditTarget, Model, ModelError, Object, ObjectId, Shape, SlideAnimation, Snapshot,
    Table, Version,
};

const RESULT: u32 = 1;

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }
}

struct Book {
    doc: Document,
    sheet: ObjectId,
    note: ObjectId,
}

impl Book {
    fn new() -> Self {
        let mut model = Model::default();
        let mut table = Table::new(1, 2).unwrap();
        table.set_value(0, 0, CellValue::Number(0.0)).unwrap();
        table
            .set_value(0, RESULT, CellValue::Formula("=A1*2".into()))
            .unwrap();
        let sheet = model.insert(Object::Table(table)).unwrap();
        let note = model.insert(Object::Paragraph(String::new())).unwrap();
        Self {
            doc: Document::new(model).unwrap(),
            sheet,
            note,
        }
    }

    fn at(&self, column: u32) -> CellAddress {
        CellAddress {
            table: self.sheet,
            row: 0,
            column,
        }
    }

    fn input(&self, snapshot: &Snapshot) -> f64 {
        let Object::Table(table) = snapshot.model().object(self.sheet).unwrap() else {
            panic!()
        };
        let CellValue::Number(value) = table.value(0, 0) else {
            panic!()
        };
        value
    }

    fn view(&self, snapshot: &Snapshot) -> (f64, String, Option<CalculatedValue>) {
        let note = EditTarget::Object(self.note);
        (
            self.input(snapshot),
            note.text(snapshot.model()).unwrap().to_owned(),
            snapshot.confirmed_result(self.at(RESULT)).cloned(),
        )
    }

    fn double(&self, base: &Snapshot) -> (CellAddress, CalculatedValue) {
        (
            self.at(RESULT),
            CalculatedValue::Number(self.input(base) * 2.0),
        )
    }

    fn set(&self, version: Version, value: f64) -> Result<Snapshot, ModelError> {
        self.doc.edit(version, |tx| {
            let Object::Table(table) = tx.model().object(self.sheet)? else {
                return Err(ModelError::InvalidLocation);
            };
            let mut table = table.clone();
            table.set_value(0, 0, CellValue::Number(value)).unwrap();
            tx.replace(self.sheet, Object::Table(table))
        })
    }

    fn append(&self, version: Version, text: &str) -> Result<Snapshot, ModelError> {
        self.doc.edit(version, |tx| {
            let Object::Paragraph(old) = tx.model().object(self.note)? else {
                return Err(ModelError::InvalidLocation);
            };
            let next = format!("{old}{text}");
            tx.replace(self.note, Object::Paragraph(next))
        })
    }

    fn run(&self, step: &Step, base: &Snapshot) -> Result<Snapshot, ModelError> {
        let version = base.version();
        match step {
            Step::Set(value) => self.set(version, *value),
            Step::Append(text) => self.append(version, text),
            Step::Undo => self.doc.undo(version),
            Step::Redo => self.doc.redo(version),
            Step::Calculate => {
                let ticket = self.doc.begin_calculation(version)?;
                self.doc.publish_calculation(ticket, [self.double(base)])
            }
            Step::CancelledCalculation => {
                let ticket = self.doc.begin_calculation(version)?;
                let cancel = AtomicBool::new(false);
                let updates = [self.double(base)].into_iter().inspect(|_| {
                    cancel.store(true, Ordering::Release);
                });
                self.doc.publish_calculation_until(ticket, updates, &cancel)
            }
            Step::CancelledBatch => {
                let note = EditTarget::Object(self.note);
                let edits = [BatchEdit::Text {
                    target: note,
                    bytes: 0..0,
                    value: "lost",
                }];
                self.doc.edit_batch_until(version, &edits, || true)
            }
            Step::FailedEdit => self.doc.edit(version, |tx| {
                tx.replace(self.note, Object::Paragraph("lost".into()))?;
                Err(ModelError::InvalidLocation)
            }),
        }
    }
}

#[derive(Clone, Debug)]
enum Step {
    Set(f64),
    Append(String),
    Undo,
    Redo,
    Calculate,
    CancelledCalculation,
    CancelledBatch,
    FailedEdit,
}

struct Event {
    step: Step,
    base: Version,
    started: u64,
    ended: u64,
    result: Result<Snapshot, ModelError>,
}

fn stale(error: ModelError) -> bool {
    match error {
        ModelError::StaleRevision { expected, actual }
        | ModelError::StaleCalculation { expected, actual }
        | ModelError::StaleExternal { expected, actual } => expected < actual,
        _ => false,
    }
}

fn worker(book: &Book, clock: &AtomicU64, thread: u64, seed: u64, steps: u64) -> Vec<Event> {
    let mut rng = Rng(seed.wrapping_mul(0x1000_0001).wrapping_add(thread));
    let mut events = Vec::new();
    let mut base = book.doc.snapshot().unwrap();
    for index in 0..steps {
        // Sometimes the caller has not yet seen the latest commit.
        if rng.below(4) != 0 {
            base = book.doc.snapshot().unwrap();
        }
        let step = match rng.below(10) {
            0 | 1 => Step::Set((thread * 1000 + index) as f64),
            2 | 3 => Step::Append(format!("{thread}.{index};")),
            4 => Step::Undo,
            5 => Step::Redo,
            6 => Step::Calculate,
            7 => Step::CancelledCalculation,
            8 => Step::CancelledBatch,
            _ => Step::FailedEdit,
        };
        let started = clock.fetch_add(1, Ordering::SeqCst);
        let result = book.run(&step, &base);
        let ended = clock.fetch_add(1, Ordering::SeqCst);
        if let Ok(snapshot) = &result {
            let (input, _, calculated) = book.view(snapshot);
            if let Some(calculated) = calculated {
                assert_eq!(calculated, CalculatedValue::Number(input * 2.0));
            }
        }
        events.push(Event {
            step,
            base: base.version(),
            started,
            ended,
            result,
        });
    }
    events
}

// Commits form one chain of versions. That chain must respect real time and replay on one thread.
fn check(book: &Book, initial: Version, events: &[Event], seed: u64) {
    let mut next: HashMap<Version, &Event> = HashMap::new();
    for event in events {
        if let Ok(snapshot) = &event.result {
            assert_eq!(snapshot.previous_version(), event.base, "seed {seed}");
            let other = next.insert(event.base, event);
            assert!(
                other.is_none(),
                "seed {seed}: two commits on {:?}",
                event.base
            );
        }
    }
    let commits = next.len();
    let single = Book::new();
    let mut version = initial;
    let mut position = HashMap::from([(initial, (0, false, false))]);
    let mut order = Vec::new();
    let mut latest = 0;
    while let Some(event) = next.remove(&version) {
        let snapshot = event.result.as_ref().unwrap();
        assert!(
            event.ended > latest,
            "seed {seed}: {:?} commits before a finished one",
            event.step
        );
        latest = latest.max(event.started);
        let before = single.doc.snapshot().unwrap();
        let replayed = single.run(&event.step, &before).unwrap_or_else(|error| {
            panic!("seed {seed}: {:?} is not legal: {error:?}", event.step)
        });
        assert_eq!(
            single.view(&replayed),
            book.view(snapshot),
            "seed {seed} {:?}",
            event.step
        );
        assert_eq!(replayed.kind(), snapshot.kind());
        version = snapshot.version();
        assert_eq!(replayed.version().revision, version.revision);
        order.push(event);
        let doc = &single.doc;
        let undo = doc.can_undo(replayed.version()).unwrap();
        let redo = doc.can_redo(replayed.version()).unwrap();
        position.insert(version, (order.len(), undo, redo));
    }
    assert_eq!(
        order.len(),
        commits,
        "seed {seed}: a commit is outside the chain"
    );
    assert_eq!(book.doc.snapshot().unwrap().version(), version);
    for event in events {
        let Err(error) = event.result else {
            continue;
        };
        let (index, undo, redo) = position[&event.base];
        let superseded = order
            .get(index)
            .is_some_and(|later| later.started < event.ended);
        let explained = match error {
            ModelError::NothingToUndo => matches!(event.step, Step::Undo) && !undo,
            ModelError::NothingToRedo => matches!(event.step, Step::Redo) && !redo,
            ModelError::Cancelled => {
                matches!(
                    event.step,
                    Step::CancelledCalculation | Step::CancelledBatch
                )
            }
            ModelError::InvalidLocation => matches!(event.step, Step::FailedEdit),
            // A newer round, committed or not, retires an older ticket for the same version.
            ModelError::StaleCalculation { .. } => stale(error),
            _ => stale(error) && superseded,
        };
        assert!(
            explained,
            "seed {seed}: {:?} failed with {error:?}",
            event.step
        );
    }
}

fn race(seed: u64, threads: u64, steps: u64) {
    let book = Book::new();
    let initial = book.doc.snapshot().unwrap().version();
    let clock = AtomicU64::new(1);
    let start = Barrier::new(threads as usize);
    let events: Vec<Event> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|thread| {
                let (book, clock, start) = (&book, &clock, &start);
                scope.spawn(move || {
                    start.wait();
                    worker(book, clock, thread, seed, steps)
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    check(&book, initial, &events, seed);
}

#[test]
fn concurrent_commits_match_one_legal_single_threaded_order() {
    let rounds = std::env::var("EOC_ORDER_ROUNDS")
        .map_or(if cfg!(miri) { 2 } else { 40 }, |n| n.parse().unwrap());
    let steps = if cfg!(miri) { 6 } else { 30 };
    for seed in 0..rounds {
        race(seed, 3, steps);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    LoadEdit,
    CommitEdit,
    LoadUndo,
    CommitUndo,
    BeginCalculation,
    Publish,
    Cancel,
}

const ACTORS: [&[Turn]; 4] = [
    &[Turn::LoadEdit, Turn::CommitEdit],
    &[Turn::LoadUndo, Turn::CommitUndo],
    &[Turn::BeginCalculation, Turn::Publish],
    &[Turn::Cancel],
];

fn orders(taken: &mut [usize; 4], path: &mut Vec<Turn>, visit: &mut impl FnMut(&[Turn])) {
    let mut done = true;
    for actor in 0..ACTORS.len() {
        if let Some(&turn) = ACTORS[actor].get(taken[actor]) {
            done = false;
            taken[actor] += 1;
            path.push(turn);
            orders(taken, path, visit);
            path.pop();
            taken[actor] -= 1;
        }
    }
    if done {
        visit(path);
    }
}

// The reference is a list of inputs, a cursor and the version each actor loaded.
fn replay(order: &[Turn]) {
    let book = Book::new();
    let doc = &book.doc;
    let first = book.set(doc.snapshot().unwrap().version(), 1.0).unwrap();
    let mut inputs = vec![0.0, 1.0];
    let mut commits = 0;
    let mut calculated = None;
    let cancel = AtomicBool::new(false);
    let mut edit = None;
    let mut undo = None;
    let mut ticket: Option<(Calculation, Snapshot, i32)> = None;
    let mut last = first;
    for turn in order {
        let current = doc.snapshot().unwrap();
        assert_eq!(current.version(), last.version(), "{order:?}");
        match turn {
            Turn::LoadEdit => edit = Some((current.version(), commits)),
            Turn::LoadUndo => undo = Some((current.version(), commits)),
            Turn::BeginCalculation => {
                let round = doc.begin_calculation(current.version()).unwrap();
                ticket = Some((round, current, commits));
            }
            Turn::Cancel => cancel.store(true, Ordering::Release),
            Turn::CommitEdit => {
                let (version, seen) = edit.unwrap();
                match book.set(version, 7.0) {
                    Ok(next) => {
                        assert_eq!(seen, commits, "{order:?}");
                        inputs.push(7.0);
                        calculated = None;
                        last = next;
                        commits += 1;
                    }
                    Err(error) => assert!(stale(error) && seen < commits, "{order:?}"),
                }
            }
            Turn::CommitUndo => {
                let (version, seen) = undo.unwrap();
                match doc.undo(version) {
                    Ok(next) => {
                        assert_eq!(seen, commits, "{order:?}");
                        inputs.pop();
                        calculated = None;
                        last = next;
                        commits += 1;
                    }
                    Err(error) => assert!(stale(error) && seen < commits, "{order:?}"),
                }
            }
            Turn::Publish => {
                let (round, base, seen) = ticket.take().unwrap();
                let update = [book.double(&base)];
                match doc.publish_calculation_until(round, update, &cancel) {
                    Ok(next) => {
                        assert!(
                            seen == commits && !cancel.load(Ordering::Acquire),
                            "{order:?}"
                        );
                        calculated = Some(inputs[inputs.len() - 1] * 2.0);
                        last = next;
                        commits += 1;
                    }
                    Err(ModelError::Cancelled) => assert!(cancel.load(Ordering::Acquire)),
                    Err(error) => assert!(stale(error) && seen < commits, "{order:?}"),
                }
            }
        }
        let now = doc.snapshot().unwrap();
        let (input, _, result) = book.view(&now);
        assert_eq!(input, inputs[inputs.len() - 1], "{order:?}");
        if let Some(value) = calculated {
            assert_eq!(result, Some(CalculatedValue::Number(value)), "{order:?}");
        }
        if let Some(CalculatedValue::Number(value)) = result {
            assert_eq!(value, input * 2.0, "{order:?} publishes a stale result");
        }
    }
}

#[test]
fn every_interleaving_of_edit_undo_calculation_and_cancel_is_legal() {
    let mut count = 0;
    orders(&mut [0; 4], &mut Vec::new(), &mut |order| {
        // Miri replays a fixed sample. The native run replays all of them.
        if !cfg!(miri) || count % 45 == 0 {
            replay(order);
        }
        count += 1;
    });
    assert_eq!(count, 630);
}

#[test]
fn a_commit_during_a_transaction_wins_and_the_outer_one_leaves_nothing() {
    let book = Book::new();
    let base = book.doc.snapshot().unwrap();
    let mut inner = None;
    let outer = book.doc.edit(base.version(), |tx| {
        tx.replace(book.note, Object::Paragraph("outer".into()))?;
        inner = Some(book.append(base.version(), "inner")?);
        Ok(())
    });
    assert!(stale(outer.err().unwrap()));
    let now = book.doc.snapshot().unwrap();
    assert_eq!(now.version(), inner.unwrap().version());
    assert_eq!(book.view(&now).1, "inner");
    assert_eq!(book.view(&book.doc.undo(now.version()).unwrap()).1, "");
}

#[test]
fn readers_keep_their_version_and_the_last_owner_releases_shared_data() {
    let bytes: Arc<[u8]> = Arc::from([7; 32]);
    let mut model = Model::default();
    let key = model.record_external(Some(bytes.clone())).unwrap();
    let id = model.insert(Object::Paragraph("0".into())).unwrap();
    let doc = Document::new(model).unwrap();
    let steps = if cfg!(miri) { 4 } else { 200 };
    thread::scope(|scope| {
        for _ in 0..3 {
            let snapshot = doc.snapshot().unwrap();
            let expected = snapshot.version().revision.to_string();
            let key = key.id();
            scope.spawn(move || {
                for _ in 0..steps {
                    let copy = snapshot.clone();
                    let text = EditTarget::Object(id).text(copy.model()).unwrap();
                    assert_eq!(text, expected);
                    assert_eq!(copy.model().external(key).unwrap(), Some(&[7; 32][..]));
                }
            });
            let version = doc.snapshot().unwrap().version();
            let text = (version.revision + 1).to_string();
            doc.edit(version, |tx| tx.replace(id, Object::Paragraph(text)))
                .unwrap();
        }
        let version = doc.snapshot().unwrap().version();
        doc.update_external(version, &key, Arc::from([8; 4]))
            .unwrap();
    });
    let held = doc.snapshot().unwrap();
    drop(doc);
    assert_eq!(held.model().external(key.id()).unwrap(), Some(&[8; 4][..]));
    drop(held);
    assert_eq!(Arc::strong_count(&bytes), 1);
}

#[test]
fn undo_and_redo_of_an_insertion_work_on_an_animated_slide() {
    let shape = |text: &str| Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 360_000,
        height_emu: 180_000,
        shape: Shape::TextBox(text.into()),
    };
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let title = model.insert_on_slide(slide, shape("title")).unwrap();
    let doc = Document::new(model).unwrap();
    let start = doc.snapshot().unwrap();
    let effect = SlideAnimation::new(title, AnimationEffect::PRESETS[0].clone());
    let animated = doc
        .edit(start.version(), |tx| {
            tx.insert_animation(slide, 0, effect.clone())
        })
        .unwrap();
    let inserted = doc
        .edit(animated.version(), |tx| {
            tx.insert_on_slide(slide, shape("new")).map(drop)
        })
        .unwrap();
    let back = doc.undo(inserted.version()).unwrap();
    assert_eq!(back.content_id(), animated.content_id());
    assert_eq!(back.model().slide_animations(slide).unwrap(), [effect]);
    let again = doc.redo(back.version()).unwrap();
    assert_eq!(again.content_id(), inserted.content_id());
}
