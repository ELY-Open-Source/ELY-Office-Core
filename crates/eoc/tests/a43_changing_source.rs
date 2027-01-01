//! Acceptance flow A43: the source file changes while its parts are still being read.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eoc::model::{EditTarget, Object, Snapshot};
use eoc::storage::{CommitError, Purpose, Storage, Target, Write};
use eoc::{Conformance, FileError, FileFormat, SaveTarget, Session, Source};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const LINES: usize = 60;

fn fail(error: impl std::fmt::Debug) -> Box<dyn std::error::Error> {
    format!("{error:?}").into()
}

fn document(word: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .map_err(fail)?;
    let doc = session.document(id).map_err(fail)?;
    let blank = doc.snapshot().map_err(fail)?;
    let first = blank.model().order()[0];
    let done = doc
        .edit(blank.version(), |tx| {
            tx.replace(first, Object::Paragraph(format!("{word}0")))?;
            for n in 1..LINES {
                tx.insert(Object::Paragraph(format!("{word}{n}")))?;
            }
            Ok(())
        })
        .map_err(fail)?;
    session.encode(&done, SaveTarget::NewFile).map_err(fail)
}

fn text(snapshot: &Snapshot) -> Result<Vec<String>> {
    let model = snapshot.model();
    model
        .order()
        .iter()
        .map(|&id| Ok(EditTarget::Object(id).text(model).map_err(fail)?.to_owned()))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Truncate,
    Rewrite,
    Replace,
}

fn disturb(change: Change, path: &Path, other: &[u8]) -> Result {
    match change {
        Change::Truncate => OpenOptions::new().write(true).open(path)?.set_len(100)?,
        Change::Rewrite => {
            let mut file = OpenOptions::new().write(true).open(path)?;
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(other)?;
        }
        Change::Replace => {
            let fresh = path.with_extension("new");
            fs::write(&fresh, other)?;
            fs::rename(&fresh, path)?;
        }
    }
    Ok(())
}

fn names(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut all = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    all.sort();
    Ok(all)
}

fn run(change: Change, folder: &Path) -> Result {
    let (ours, theirs) = (document("A")?, document("B")?);
    let files = folder.join("files");
    fs::create_dir_all(&files)?;
    let path = files.join("source.docx");
    fs::write(&path, &ours)?;
    let storage = Storage::open(&folder.join("records"))?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session
        .open_first(
            Source {
                file: &file,
                credential: None,
            },
            1,
        )
        .map_err(fail)?;
    let partial = session
        .document(id)
        .map_err(fail)?
        .snapshot()
        .map_err(fail)?;
    assert!(text(&partial)?.len() < LINES);
    assert!(session.encode(&partial, SaveTarget::NewFile).is_err());

    disturb(change, &path, &theirs)?;
    let on_disk = fs::read(&path)?;
    // The rest comes from the version that was opened, or nothing more is read at all.
    while let Some(batch) = session.prepare_load(id, 16).map_err(fail)? {
        session.publish_load(id, batch).map_err(fail)?;
    }
    let whole = session
        .document(id)
        .map_err(fail)?
        .snapshot()
        .map_err(fail)?;
    let expected: Vec<_> = (0..LINES).map(|n| format!("A{n}")).collect();
    assert_eq!(text(&whole)?, expected, "{change:?}");
    let current = File::open(&path)?;
    assert_eq!(
        session.check_source(id, &current),
        Err(FileError::SourceChanged),
        "{change:?}"
    );

    // Saving over the changed file is refused by name, whatever the caller does first.
    let first = whole.model().order()[0];
    let edited = session
        .document(id)
        .map_err(fail)?
        .edit(whole.version(), |tx| {
            tx.replace(first, Object::Paragraph("C".into()))
        })
        .map_err(fail)?;
    let target = Target::existing(&path).map_err(fail)?;
    let refused = session.plan_write(&edited, Purpose::Save, target);
    assert!(refused.is_err(), "{change:?}");
    assert_eq!(fs::read(&path)?, on_disk);

    // Exports run next to each other. The cancelled one leaves no file behind.
    let listed = names(&files)?;
    let bytes = session.encode(&edited, SaveTarget::NewFile).map_err(fail)?;
    let job = |name: &str| -> Result<Write> {
        let target = Target::new_file(&files.join(name)).map_err(fail)?;
        Write::copy(&edited, bytes.clone(), target).map_err(fail)
    };
    let (kept, dropped) = (job("kept.docx")?, job("dropped.docx")?);
    let (stop, go) = (AtomicBool::new(true), AtomicBool::new(false));
    std::thread::scope(|scope| {
        let cancelled = scope.spawn(|| storage.commit(dropped, &stop).map(drop));
        let written = scope.spawn(|| storage.commit(kept, &go).map(drop));
        assert!(matches!(
            cancelled.join().unwrap(),
            Err(CommitError::Cancelled)
        ));
        assert!(written.join().unwrap().is_ok());
    });
    let mut now = names(&files)?;
    now.retain(|name| !listed.contains(name));
    assert_eq!(now, [files.join("kept.docx")], "{change:?}");

    // Bytes and snapshots taken before closing stay valid. The document itself is gone.
    let part = session
        .part(id, "word/document.xml")
        .map_err(fail)?
        .to_vec();
    session.close(id).map_err(fail)?;
    assert!(session.part(id, "word/document.xml").is_err());
    assert!(session.document(id).is_err());
    drop((session, current));
    assert!(part.windows(3).any(|w| w == b"A59"));
    assert_eq!(text(&whole)?, expected);
    assert_eq!(fs::read(&path)?, on_disk);
    let mut copy = Session::default();
    let id = copy
        .open_bytes(&fs::read(files.join("kept.docx"))?)
        .map_err(fail)?;
    let copy = copy.document(id).map_err(fail)?.snapshot().map_err(fail)?;
    assert_eq!(text(&copy)?[0], "C");
    assert_eq!(text(&copy)?[1..], expected[1..]);
    Ok(())
}

#[test]
fn a43_a_source_that_changes_during_loading_is_read_from_one_version_and_never_overwritten()
-> Result {
    for change in [Change::Truncate, Change::Rewrite, Change::Replace] {
        let folder =
            std::env::temp_dir().join(format!("eoc-a43-{change:?}-{}", std::process::id()));
        fs::create_dir_all(&folder)?;
        let result = run(change, &folder);
        fs::remove_dir_all(&folder)?;
        result?;
    }
    Ok(())
}
