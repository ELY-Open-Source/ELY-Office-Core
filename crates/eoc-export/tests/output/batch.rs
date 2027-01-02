use super::*;
use eoc_export::PageSelection;
use eoc_export::batch::{
    Cause, Content, File, Item, Outcome, Part, Progress, Signal, Sink, Stage, Target, run,
};
use eoc_export::image::{ImageOptions, PageError};
use eoc_export::print::{Duplex, Medium, Ticket};
use eoc_export::show;
use eoc_render::decode_image;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::rc::Rc;

type Files = Rc<RefCell<BTreeMap<(usize, u64), Vec<u8>>>>;

struct Stream {
    key: (usize, u64),
    files: Files,
    room: usize,
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let count = data.len().min(self.room);
        if count == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.room -= count;
        let mut files = self.files.borrow_mut();
        files.get_mut(&self.key).unwrap().extend(&data[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Disk {
    staged: Files,
    closed: Vec<File>,
    published: BTreeMap<(usize, u64), Vec<u8>>,
    /// Bytes accepted per file of one item.
    full: Option<(usize, usize)>,
    refuse_commit: Option<usize>,
}

impl Sink for Disk {
    type Stream = Stream;
    type Error = &'static str;

    fn open(&mut self, file: File) -> Result<Stream, &'static str> {
        let part = match file.part {
            Part::Document => 0,
            Part::Page(n) => u64::from(n),
            Part::Side { sheet, back } => 2 * sheet + u64::from(back),
        };
        let key = (file.item, part);
        assert!(self.staged.borrow_mut().insert(key, Vec::new()).is_none());
        self.closed.push(file);
        let room = self
            .full
            .filter(|f| f.0 == file.item)
            .map_or(usize::MAX, |f| f.1);
        Ok(Stream {
            key,
            files: self.staged.clone(),
            room,
        })
    }

    fn close(&mut self, stream: Stream) -> Result<(), &'static str> {
        drop(stream);
        Ok(())
    }

    fn commit(&mut self, item: usize) -> Result<(), &'static str> {
        if self.refuse_commit == Some(item) {
            return Err("commit");
        }
        let mut staged = self.staged.borrow_mut();
        let ready: Vec<_> = staged.keys().filter(|k| k.0 == item).copied().collect();
        for key in ready {
            self.published.insert(key, staged.remove(&key).unwrap());
        }
        Ok(())
    }

    fn discard(&mut self, item: usize) -> Result<(), &'static str> {
        assert_eq!(Rc::strong_count(&self.staged), 1);
        self.staged.borrow_mut().retain(|k, _| k.0 != item);
        Ok(())
    }
}

fn images() -> Target {
    Target::Images {
        options: ImageOptions {
            dpi: 48,
            ..Default::default()
        },
        format: Format::Png,
    }
}

fn document(state: Snapshot, target: Target) -> Item {
    Item {
        snapshot: state,
        fonts: fonts(),
        content: Content::Document { options: options() },
        selection: PageSelection::default(),
        target,
    }
}

fn presentation(colors: &[[u8; 3]], target: Target) -> Item {
    let (snapshot, slides) = deck([2 * INCH, INCH], colors);
    Item {
        snapshot,
        fonts: fonts(),
        content: Content::Slides {
            slides,
            options: show::Options::default(),
        },
        selection: PageSelection::default(),
        target,
    }
}

fn workbook(target: Target) -> Item {
    let doc = eoc_table::workbook::new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    let snapshot = doc
        .edit(base.version(), |tx| {
            for row in 0..6 {
                let at = eoc_model::CellAddress {
                    table: id,
                    row,
                    column: 0,
                };
                eoc_table::edit::set_value(tx, at, eoc_model::CellValue::Number(1.))?;
            }
            eoc_table::print::set_settings(tx, id, super::sheets::settings(6, 1, 100))
        })
        .unwrap();
    Item {
        snapshot,
        fonts: fonts(),
        content: Content::Workbook {
            sheets: Vec::new(),
            locale: eoc_table::format::Locale::EnUs,
            context: super::sheets::CONTEXT,
            page_limit: 8,
            options: eoc_export::sheet::SheetOptions {
                screen: 96,
                style: style(),
                allow_omissions: false,
                values: Default::default(),
            },
        },
        selection: PageSelection::default(),
        target,
    }
}

fn published(disk: &Disk, item: usize) -> Vec<u64> {
    disk.published
        .keys()
        .filter(|k| k.0 == item)
        .map(|k| k.1)
        .collect()
}

#[test]
fn failures_in_one_item_leave_the_others_complete_and_publish_nothing_of_their_own() {
    let mut disk = Disk {
        full: Some((3, 200)),
        refuse_commit: Some(5),
        ..Default::default()
    };
    let mut ticket = Ticket::new(Medium {
        size: [2 * INCH, INCH],
        unprintable: [0; 4],
        tray: None,
    });
    ticket.duplex = Duplex::LongEdge;
    let print = Target::Print {
        ticket,
        dpi: 48,
        format: Format::Jpeg(80),
    };
    let load = |index| match index {
        0 => Ok(document(text_pages(3), Target::Pdf(Default::default()))),
        1 => Err("load"),
        2 => Ok(workbook(images())),
        3 => Ok(presentation(&[RED, BLUE], images())),
        4 => Ok(workbook(Target::Pdf(Default::default()))),
        5 => Ok(presentation(&[RED], images())),
        6 => Ok(presentation(&[RED, BLUE, RED], print.clone())),
        _ => unreachable!(),
    };
    let mut stages = Vec::new();
    let outcomes = run(7, load, &mut disk, &mut |progress: Progress| {
        assert_eq!(progress.items, 7);
        if stages.last() != Some(&(progress.item, progress.stage)) {
            stages.push((progress.item, progress.stage));
        }
        Signal::Continue
    });
    assert_eq!(outcomes.len(), 7);
    let receipt = |index: usize| match &outcomes[index] {
        Outcome::Written(receipt) => receipt,
        other => panic!("{other:?}"),
    };
    assert_eq!(receipt(0).files, 1);
    let pdf = &disk.published[&(0, 0)];
    assert_eq!(receipt(0).bytes, pdf.len() as u64);
    assert!(pdf.starts_with(b"%PDF-1.7") && pdf.ends_with(b"%%EOF\n"));
    assert!(matches!(
        outcomes[1],
        Outcome::Failed {
            cause: Cause::Load("load"),
            cleanup: None
        }
    ));
    assert_eq!(published(&disk, 2), [1, 2]);
    assert!(matches!(
        &outcomes[3],
        Outcome::Failed { cause: Cause::Output(PageError::Io(e)), cleanup: None }
            if e.kind() == io::ErrorKind::StorageFull
    ));
    let pdf = &disk.published[&(4, 0)];
    assert_eq!((receipt(4).files, receipt(4).bytes), (1, pdf.len() as u64));
    assert!(pdf.starts_with(b"%PDF-1.7") && pdf.ends_with(b"%%EOF\n"));
    assert!(matches!(
        outcomes[5],
        Outcome::Failed {
            cause: Cause::Commit("commit"),
            cleanup: None
        }
    ));
    for index in [1, 3, 5] {
        assert!(published(&disk, index).is_empty());
    }
    assert_eq!(receipt(6).files, 4);
    assert_eq!(published(&disk, 6), [0, 1, 2, 3]);
    let last = decode_image(&disk.published[&(6, 3)], 0).unwrap().page;
    assert!(last.rgba.iter().all(|&v| v >= 254));
    // Only the refused commit keeps staged files, and those are the sink's to resolve.
    assert!(disk.staged.borrow().keys().all(|k| k.0 == 5));
    assert!(stages.contains(&(0, Stage::Layout { pages: 3 })));
    let count = |item| {
        stages
            .iter()
            .filter(|(i, s)| *i == item && matches!(s, Stage::Files { .. }))
            .count()
    };
    assert_eq!((count(2), count(6)), (2, 4));
    assert!(stages.is_sorted_by_key(|(item, _)| *item));
}

#[test]
fn cancelling_one_item_or_the_rest_never_publishes_its_finished_pages() {
    let four = [RED, BLUE, RED, BLUE];
    let mut disk = Disk::default();
    let load = |_| Ok::<_, ()>(presentation(&four, images()));
    let mut opened = 0;
    let outcomes = run(
        4,
        load,
        &mut disk,
        &mut |progress| match (progress.item, progress.stage) {
            (1, Stage::Files { done: 2, .. }) => Signal::CancelItem,
            (2, Stage::Committing) => {
                opened += 1;
                Signal::CancelAll
            }
            _ => Signal::Continue,
        },
    );
    assert_eq!(opened, 1);
    assert!(matches!(outcomes[0], Outcome::Written(_)));
    for outcome in &outcomes[1..] {
        assert!(matches!(outcome, Outcome::Cancelled { cleanup: None }));
    }
    assert_eq!(published(&disk, 0), [1, 2, 3, 4]);
    assert_eq!(disk.published.len(), 4);
    assert!(disk.staged.borrow().is_empty());
    assert_eq!(disk.closed.iter().filter(|f| f.item == 1).count(), 2);
    assert!(disk.closed.iter().all(|f| f.item != 3));
}

#[test]
fn a_long_document_stops_between_laid_out_pages() {
    let mut disk = Disk::default();
    let state = text_pages(40);
    let mut last = 0;
    let load = |_| Ok::<_, ()>(document(state.clone(), Target::Pdf(Default::default())));
    let outcomes = run(1, load, &mut disk, &mut |progress| {
        if let Stage::Layout { pages } = progress.stage {
            last = pages;
            if pages > 0 {
                return Signal::CancelItem;
            }
        }
        Signal::Continue
    });
    assert!(matches!(outcomes[0], Outcome::Cancelled { cleanup: None }));
    assert!((1..40).contains(&last));
    assert!(disk.closed.is_empty());
}
