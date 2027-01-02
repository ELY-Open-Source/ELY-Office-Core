//! Clips that go from one process to another through their host.

use eoc::MAX_CLIP_BYTES;
use eoc::desk::TrackedEdit;
use eoc::model::CalculatedValue;
use eoc::table::format::Locale;

use super::*;

fn trace(host: Host) -> Trace {
    Trace {
        host,
        document: 0,
        revision: 0,
        names: Names::default(),
        lines: Vec::new(),
    }
}

fn worker() -> Host {
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    let worker = Worker::start(program, Start::OnDemand, local_handshake()).unwrap();
    Host::in_worker(worker).unwrap()
}

/// Runs a case between two sessions of this process and between two workers.
#[track_caller]
fn apart(case: impl Fn(Trace, Trace) -> Result) {
    for host in [Host::in_process, worker] {
        case(trace(host()), trace(host())).unwrap();
    }
}

fn start(trace: &mut Trace, format: FileFormat) -> Result {
    trace.create(format)?;
    trace.attach()?;
    Ok(())
}

fn on_slide(trace: &mut Trace) -> Result<Vec<ObjectInfo>> {
    let slide = trace.slides()?[0].id;
    let objects = trace.objects()?.into_iter();
    Ok(objects.filter(|o| o.slide == Some(slide)).collect())
}

/// Opens a document with one word on each of two places and copies the first. Everything else in it
/// says "secret".
fn copied(mut source: Trace, format: FileFormat) -> Result<Vec<u8>> {
    start(&mut source, format)?;
    let secret = || "secret".to_owned();
    match format {
        DOCX => {
            let blank = source.objects()?.len();
            source.edit(paragraphs(&["secret", "a word secret", "secret"]))?;
            let id = source.objects()?[blank + 1].id;
            source.run(caret(id.into_target(), 2))?;
            source.run(Command::SelectText {
                target: id.into_target(),
                at: Position::Utf8(6),
                mode: SelectMode::Extend,
            })?;
        }
        XLSX => {
            let sheet = source.objects()?[0].id;
            let set = |row, value| Operation::SetCell {
                cell: cell(sheet, row, 1),
                value: CellValue::Text(value),
            };
            source.edit(Command::Transaction(vec![
                Operation::RenameSheet {
                    sheet,
                    name: secret(),
                },
                set(0, secret()),
                set(1, "word".to_owned()),
                set(2, secret()),
            ]))?;
            source.run(Command::SelectTargets(vec![EditTarget::Cell(cell(
                sheet, 1, 1,
            ))]))?;
        }
        _ => {
            let slide = source.slides()?[0].id;
            let add = |left, text| Operation::InsertDrawing {
                slide: Some(slide),
                frame: frame(left, 100_000),
                figure: Figure::TextBox(text),
            };
            source.edit(Command::Transaction(vec![
                add(100_000, "word".to_owned()),
                add(2_000_000, secret()),
                Operation::SetNotes {
                    slide,
                    text: secret(),
                },
            ]))?;
            let objects = on_slide(&mut source)?;
            let word = objects[objects.len() - 2].id.into_target();
            source.run(Command::SelectTargets(vec![word]))?;
        }
    }
    let report = source.run(Command::Copy)?.copied.unwrap();
    assert!(!report.confidential);
    source.edit(Command::Undo)?;
    let data = source.host.take_clip(source.document, report.clip)?;
    // The source goes away before anybody pastes.
    source.host.close(source.document)?;
    source.host.shutdown().unwrap();
    Ok(data)
}

/// Every part of the file in a package, joined.
fn content(package: &[u8]) -> Vec<u8> {
    let at = package.windows(4).position(|w| w == b"PK\x03\x04").unwrap();
    let mut file = ZipArchive::new(Cursor::new(&package[at..])).unwrap();
    let mut all = Vec::new();
    for index in 0..file.len() {
        let mut part = file.by_index(index).unwrap();
        all.extend(part.name().unwrap().as_bytes());
        part.read_to_end(&mut all).unwrap();
    }
    all
}

#[test]
fn each_application_pastes_what_every_other_one_copied_before_it_ended() {
    for from in [DOCX, XLSX, PPTX] {
        for to in [DOCX, XLSX, PPTX] {
            apart(|source, mut target| {
                let data = copied(source, from)?;
                let parts = content(&data);
                assert!(!parts.windows(6).any(|w| w == b"secret"), "{from:?}");

                start(&mut target, to)?;
                let before = target.objects()?.len();
                let target_cell = (to == XLSX)
                    .then(|| target.objects().map(|objects| cell(objects[0].id, 3, 2)))
                    .transpose()?;
                match to {
                    DOCX => {
                        target.edit(paragraphs(&["<>"]))?;
                        let id = target.objects()?[before].id.into_target();
                        target.run(caret(id, 1))?;
                    }
                    XLSX => {
                        let at = EditTarget::Cell(target_cell.unwrap());
                        target.run(Command::SelectTargets(vec![at]))?;
                    }
                    _ => {}
                }
                let report = target.host.give_clip(target.document, data)?;
                let question = Query::ClipText(report.clip);
                assert_eq!(target.ask(question)?, Answer::Text("word".to_owned()));
                let start = target.revision;
                target.run(Command::PasteClip(report.clip))?;
                assert_eq!(target.revision, start + 1);
                let objects = target.objects()?;
                match to {
                    DOCX if from != XLSX => {
                        let text = target.text(objects[before].id.into_target())?;
                        assert_eq!(text, "<word>");
                    }
                    DOCX => assert!(objects.len() > before + 1, "{from:?} {objects:?}"),
                    XLSX => {
                        let text = target.text(EditTarget::Cell(target_cell.unwrap()))?;
                        assert_eq!(text, "word");
                    }
                    _ => assert_eq!(objects.len(), before + 1, "{from:?}"),
                }
                target.run(Command::Undo)?;
                target.host.shutdown().unwrap();
                Ok(())
            });
        }
    }
}

#[test]
fn a_package_keeps_formats_results_and_whole_slides() {
    apart(|mut source, mut target| {
        start(&mut source, XLSX)?;
        let sheet = source.objects()?[0].id;
        let set = |row, text: &str| Operation::SetCell {
            cell: cell(sheet, row, 0),
            value: CellValue::Formula(text.to_owned()),
        };
        source.edit(Command::Transaction(vec![
            Operation::SetCell {
                cell: cell(sheet, 0, 0),
                value: CellValue::Number(20.),
            },
            set(1, "=A1+1"),
            set(2, "=A2*2"),
        ]))?;
        source.edit(Command::Calculate {
            scope: eoc::desk::Scope::Edit,
            now: 1.,
            seed: 1,
        })?;
        source.run(Command::SelectTargets(vec![
            EditTarget::Cell(cell(sheet, 1, 0)),
            EditTarget::Cell(cell(sheet, 2, 0)),
        ]))?;
        let clip = source.run(Command::Copy)?.copied.unwrap().clip;
        let data = source.host.take_clip(source.document, clip)?;
        // A package can be sent on by whoever received it.
        start(&mut target, DOCX)?;
        let first = target.host.give_clip(target.document, data)?;
        let data = target.host.take_clip(target.document, first.clip)?;
        let second = target.host.give_clip(target.document, data)?;
        assert_eq!(second.clip, first.clip + 1);
        let text = target.ask(Query::ClipText(second.clip))?;
        assert_eq!(text, Answer::Text("21\n42".to_owned()));
        let old = target.ask(Query::ClipText(first.clip)).unwrap_err();
        assert_eq!(old.code, ErrorCode::InvalidHandle);

        start(&mut source, DOCX)?;
        source.edit(paragraphs(&["plain", "loud and plain", "end"]))?;
        let ids: Vec<_> = source.objects()?.iter().map(|o| o.id).collect();
        let [plain, loud, _] = *ids.last_chunk::<3>().unwrap();
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        source.edit(Command::Transaction(vec![
            Operation::FormatText {
                object: loud,
                bytes: 0..4,
                format: bold,
            },
            Operation::InsertTable {
                before: Some(loud),
                rows: 2,
                columns: 3,
            },
        ]))?;
        let table = source.objects()?;
        let table = table
            .iter()
            .rfind(|o| matches!(o.kind, ObjectKind::Table { .. }));
        source.run(Command::SelectTargets(vec![
            plain.into_target(),
            table.unwrap().id.into_target(),
            loud.into_target(),
        ]))?;
        let clip = source.run(Command::Copy)?.copied.unwrap().clip;
        let data = source.host.take_clip(source.document, clip)?;
        start(&mut target, DOCX)?;
        target.edit(paragraphs(&["tail"]))?;
        let tail = target.objects()?.last().unwrap().id.into_target();
        target.run(caret(tail, 0))?;
        let clip = target.host.give_clip(target.document, data)?.clip;
        target.run(Command::PasteClip(clip))?;
        let objects = target.objects()?;
        let [first, middle, last, end] = objects.last_chunk::<4>().unwrap();
        assert_eq!(target.text(first.id.into_target())?, "plain");
        let shape = ObjectKind::Table {
            rows: 2,
            columns: 3,
            sheet: None,
        };
        assert_eq!(middle.kind, shape);
        assert_eq!(target.text(last.id.into_target())?, "loud and plain");
        assert_eq!(end.id.into_target(), tail);
        // The bold word is still bold when it is copied once more.
        target.run(Command::SelectTargets(vec![last.id.into_target()]))?;
        let clip = target.run(Command::Copy)?.copied.unwrap().clip;
        let parts = content(&target.host.take_clip(target.document, clip)?);
        let find = |text: &str| parts.windows(text.len()).position(|w| w == text.as_bytes());
        let bold = find("<w:b/>").or_else(|| find("<w:b "));
        assert!(bold < find("loud") && find("loud") < find(" and plain"));
        assert!(bold.is_some());
        Ok(())
    });
}

#[test]
fn a_paste_says_how_many_tracked_changes_it_lost() {
    apart(|mut source, mut target| {
        start(&mut source, DOCX)?;
        source.edit(paragraphs(&["one two three", "plain"]))?;
        let objects = source.objects()?;
        let [first, second] = objects.last_chunk::<2>().unwrap();
        let (first, second) = (first.id, second.id);
        for (bytes, text) in [(0..3, ""), (5..5, "new ")] {
            source.edit(Command::Track {
                edit: TrackedEdit::Text {
                    object: first,
                    bytes,
                    text: text.to_owned(),
                },
                author: "A".to_owned(),
                created_unix_ms: None,
            })?;
        }
        start(&mut target, DOCX)?;
        let mut counts = Vec::new();
        for select in [
            vec![Command::SelectTargets(vec![first.into_target()])],
            vec![Command::SelectTargets(vec![second.into_target()])],
            // Only the insertion.
            vec![
                caret(first.into_target(), 2),
                Command::SelectText {
                    target: first.into_target(),
                    at: Position::Utf8(7),
                    mode: SelectMode::Extend,
                },
            ],
        ] {
            for command in select {
                source.run(command)?;
            }
            let copied = source.run(Command::Copy)?.copied.unwrap();
            let data = source.host.take_clip(source.document, copied.clip)?;
            let held = target.host.give_clip(target.document, data)?;
            assert_eq!(held.lost_changes, copied.lost_changes);
            let end = target.objects()?.last().unwrap().id.into_target();
            target.run(caret(end, 0))?;
            let pasted = target.run(Command::PasteClip(held.clip))?;
            assert_eq!(pasted.lost_changes, copied.lost_changes);
            counts.push(copied.lost_changes);
        }
        assert_eq!(counts, [2, 0, 1]);
        Ok(())
    });
}

#[test]
fn a_damaged_foreign_or_newer_package_changes_nothing() {
    apart(|source, mut target| {
        let data = copied(source, DOCX)?;
        start(&mut target, DOCX)?;
        let refuse = |target: &mut Trace, data: Vec<u8>, code| {
            let refused = target.host.give_clip(target.document, data).unwrap_err();
            assert_eq!(refused.code, code);
        };
        for size in (0..40).chain([data.len() / 2, data.len() - 1]) {
            refuse(&mut target, data[..size].to_vec(), ErrorCode::Corrupt);
        }
        let changed = |at: usize, value: u8| {
            let mut data = data.clone();
            data[at] = value;
            data
        };
        refuse(&mut target, changed(0, b'X'), ErrorCode::Corrupt);
        refuse(&mut target, changed(8, 2), ErrorCode::Unsupported);
        // The header says cells or slides and the file is a text document.
        for kind in [1, 2, 3, 4] {
            refuse(&mut target, changed(10, kind), ErrorCode::Corrupt);
        }
        refuse(&mut target, changed(11, 2), ErrorCode::Corrupt);
        refuse(&mut target, [&data[..], &[0]].concat(), ErrorCode::Corrupt);
        refuse(&mut target, b"PK\x03\x04".to_vec(), ErrorCode::Corrupt);
        let missing = target.ask(Query::ClipText(1)).unwrap_err();
        assert_eq!(missing.code, ErrorCode::InvalidHandle);
        assert_eq!(target.revision, 0);
        target.host.give_clip(target.document, data)?;
        Ok(())
    });
}

/// A protected workbook with 20, a hidden formula for 40 and a shown one for 60.
fn guarded() -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(XLSX).unwrap();
    let document = session.document(id).unwrap();
    let blank = document.snapshot().unwrap();
    let sheet = blank.model().order()[0];
    let made = document.edit(blank.version(), |tx| {
        let values = [
            CellValue::Number(20.),
            CellValue::Formula("=A1*2".to_owned()),
            CellValue::Formula("=A1*3".to_owned()),
        ];
        for (row, value) in values.into_iter().enumerate() {
            eoc::table::edit::set_value(tx, cell(sheet, row as u32, 0), value)?;
        }
        eoc::table::edit::configure(tx, sheet, |grid| grid.set_concealed(1..2, 0..1, true))?;
        eoc::table::workbook::protect_sheet(tx, sheet, true)
    });
    let round = document.begin_calculation(made.unwrap().version()).unwrap();
    let results = [(1, 40.), (2, 60.)];
    let results = results.map(|(row, n)| (cell(sheet, row, 0), CalculatedValue::Number(n)));
    let known = document.publish_calculation(round, results).unwrap();
    session.encode(&known, SaveTarget::NewFile).unwrap()
}

#[test]
fn a_hidden_formula_leaves_its_sheet_only_as_a_value() {
    let file = guarded();
    apart(|mut source, mut target| {
        source.document = source.host.open(&file)?;
        source.attach()?;
        let sheet = source.objects()?[0].id;
        let whole = range(sheet, 3, 1);
        let Answer::Region(seen) = source.ask(Query::Region(whole))? else {
            panic!("a region")
        };
        let forty = Some(CalculatedValue::Number(40.));
        assert_eq!(seen.cells[1].value, CellValue::Formula(String::new()));
        assert_eq!(seen.cells[1].result, forty);
        let cells = (0..3).map(|row| EditTarget::Cell(cell(sheet, row, 0)));
        source.run(Command::SelectTargets(cells.collect()))?;
        let clip = source.run(Command::Copy)?.copied.unwrap().clip;
        let data = source.host.take_clip(source.document, clip)?;
        let parts = content(&data);
        assert!(!parts.windows(4).any(|w| w == b"A1*2"));
        assert!(parts.windows(4).any(|w| w == b"A1*3"));

        start(&mut target, XLSX)?;
        let sheet = target.objects()?[0].id;
        target.run(Command::SelectTargets(vec![EditTarget::Cell(cell(
            sheet, 0, 0,
        ))]))?;
        let clip = target.host.give_clip(target.document, data)?.clip;
        target.run(Command::PasteClip(clip))?;
        let Answer::Region(seen) = target.ask(Query::Region(range(sheet, 3, 1)))? else {
            panic!("a region")
        };
        assert_eq!(seen.cells[1].value, CellValue::Number(40.));
        assert_eq!(seen.cells[2].value, CellValue::Formula("=A1*3".to_owned()));
        Ok(())
    });
}

#[test]
fn a_package_outlives_the_worker_that_wrote_it_and_keeps_to_its_size() {
    let mut source = trace(worker());
    start(&mut source, DOCX).unwrap();
    source.edit(paragraphs(&["word"])).unwrap();
    let id = source.objects().unwrap().last().unwrap().id.into_target();
    source.run(Command::SelectTargets(vec![id])).unwrap();
    let clip = source.run(Command::Copy).unwrap().copied.unwrap().clip;
    let data = source.host.take_clip(source.document, clip).unwrap();
    let pid = source.host.worker().unwrap().0.pid();
    common::stop_own_child(pid).unwrap();
    assert!(source.host.take_clip(source.document, clip).is_err());

    apart(|mut target, _| {
        start(&mut target, DOCX)?;
        let held = target.host.give_clip(target.document, data.clone())?;
        for (size, code) in [
            (MAX_CLIP_BYTES, ErrorCode::Corrupt),
            (MAX_CLIP_BYTES + 1, ErrorCode::ResourceLimit),
            (MAX_CLIP_BYTES + 8192, ErrorCode::ResourceLimit),
        ] {
            let refused = target.host.give_clip(target.document, vec![0; size]);
            assert_eq!(refused.unwrap_err().code, code, "{size}");
        }
        let text = target.ask(Query::ClipText(held.clip))?;
        assert_eq!(text, Answer::Text("word".to_owned()));
        Ok(())
    });
}

#[test]
fn a_formula_that_reads_another_sheet_stays_linked_to_its_workbook() {
    for (address, to) in [
        (Some("file:///books/prices.xlsx"), XLSX),
        (None, XLSX),
        // Nothing stores links in this format yet.
        (
            Some("file:///books/prices.xlsx"),
            FileFormat::Ods(OdfVersion::V1_4),
        ),
    ] {
        apart(|mut source, mut target| {
            start(&mut source, XLSX)?;
            source.edit(Command::Transaction(vec![Operation::AddSheet {
                name: "Prices".to_owned(),
            }]))?;
            let objects = source.objects()?;
            let (first, prices) = (objects[0].id, objects[1].id);
            source.edit(Command::Transaction(vec![
                Operation::SetCell {
                    cell: cell(prices, 2, 1),
                    value: CellValue::Number(7.),
                },
                Operation::SetCell {
                    cell: cell(first, 0, 0),
                    value: CellValue::Formula("=Prices!$B$3*2".to_owned()),
                },
            ]))?;
            source.edit(Command::Calculate {
                scope: eoc::desk::Scope::Edit,
                now: 1.,
                seed: 1,
            })?;
            for wrong in ["a b.xlsx", "https://name:word@host/a.xlsx"] {
                let refused = source.run(Command::SetAddress(Some(wrong.to_owned())));
                assert_eq!(refused.unwrap_err().code, ErrorCode::Unsupported);
            }
            source.run(Command::SetAddress(address.map(str::to_owned)))?;
            let here = EditTarget::Cell(cell(first, 0, 0));
            source.run(Command::SelectTargets(vec![here]))?;
            let clip = source.run(Command::Copy)?.copied.unwrap().clip;
            let data = source.host.take_clip(source.document, clip)?;
            source.host.close(source.document)?;

            start(&mut target, to)?;
            let sheet = target.objects()?[0].id;
            let there = EditTarget::Cell(cell(sheet, 4, 1));
            target.run(Command::SelectTargets(vec![there]))?;
            let clip = target.host.give_clip(target.document, data)?.clip;
            target.run(Command::PasteClip(clip))?;
            let linked = address.is_some() && to == XLSX;
            let expected = if linked {
                CellValue::Formula("=[1]Prices!$B$3*2".to_owned())
            } else {
                CellValue::Number(14.)
            };
            eprintln!(
                "TRY live {:?}",
                target.ask(Query::Region(range(sheet, 5, 2)))
            );
            let file = target.host.encode(target.document, target.revision)?;
            if to == XLSX {
                eprintln!(
                    "TRY file {}",
                    String::from_utf8_lossy(&content(&file))
                        .split("<sheetData")
                        .nth(1)
                        .unwrap()
                        .chars()
                        .take(600)
                        .collect::<String>()
                );
            }
            target.document = target.host.open(&file)?;
            target.revision = 0;
            let sheet = target.objects()?[0].id;
            let Answer::Region(seen) = target.ask(Query::Region(range(sheet, 5, 2)))? else {
                panic!("a region")
            };
            assert_eq!(seen.cells[0].value, expected);
            let result = linked.then_some(CalculatedValue::Number(14.));
            assert_eq!(seen.cells[0].result, result);
            Ok(())
        });
    }
}

fn html(text: &str, fragment: Option<std::ops::Range<usize>>, locale: Locale) -> Command {
    Command::HoldHtml {
        text: text.to_owned(),
        fragment,
        locale,
        year: 2027,
    }
}

fn values(trace: &mut Trace, rows: u32, columns: u32) -> Result<Vec<CellValue>> {
    let sheet = trace.objects()?[0].id;
    let Answer::Region(seen) = trace.ask(Query::Region(range(sheet, rows, columns)))? else {
        panic!("not a region");
    };
    Ok(seen.cells.into_iter().map(|cell| cell.value).collect())
}

#[test]
fn text_leaves_and_arrives_as_html_and_rtf() {
    apart(|mut source, mut target| {
        start(&mut source, DOCX)?;
        source.edit(paragraphs(&["a loud word", "after"]))?;
        let objects = source.objects()?;
        let first = objects[objects.len() - 2].id;
        source.edit(Command::Transaction(vec![Operation::FormatText {
            object: first,
            bytes: 2..6,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        }]))?;
        source.run(Command::SelectTargets(vec![first.into_target()]))?;
        let clip = source.run(Command::Copy)?.copied.unwrap().clip;
        let Answer::ClipHtml(html_of_clip) = source.ask(Query::ClipHtml(clip))? else {
            panic!("not HTML");
        };
        let Answer::ClipRtf(rtf) = source.ask(Query::ClipRtf(clip))? else {
            panic!("not RTF");
        };
        assert_eq!((html_of_clip.left_out, rtf.left_out), (0, 0));
        let fragment = &html_of_clip.text[html_of_clip.fragment.clone()];
        assert!(fragment.contains("loud") && !fragment.contains("after"));
        assert!(rtf.data.starts_with(b"{\\rtf1"));

        start(&mut target, DOCX)?;
        for command in [
            html(
                &html_of_clip.text,
                Some(html_of_clip.fragment),
                Locale::EnUs,
            ),
            Command::HoldRtf(rtf.data),
        ] {
            let held = target.run(command)?.copied.unwrap();
            assert_eq!((held.confidential, held.lost_changes), (false, 0));
            let end = target.objects()?.last().unwrap().id.into_target();
            target.run(caret(end, 0))?;
            let before = target.objects()?.len();
            target.run(Command::PasteClip(held.clip))?;
            let objects = target.objects()?;
            assert!(objects.len() >= before);
            let mut found = None;
            for object in objects.iter().rev() {
                if target
                    .text(object.id.into_target())?
                    .contains("a loud word")
                {
                    found = Some(object.id);
                    break;
                }
            }
            // The bold word is still bold when it is copied once more.
            target.run(Command::SelectTargets(vec![found.unwrap().into_target()]))?;
            let clip = target.run(Command::Copy)?.copied.unwrap().clip;
            let parts = content(&target.host.take_clip(target.document, clip)?);
            let find = |text: &str| parts.windows(text.len()).position(|w| w == text.as_bytes());
            assert!(find("<w:b/>").or_else(|| find("<w:b ")) < find("loud"));
            target.run(Command::Undo)?;
        }
        Ok(())
    });
}

#[test]
fn cells_of_a_web_spreadsheet_arrive_with_the_numbers_of_their_language() {
    apart(|mut target, _| {
        start(&mut target, XLSX)?;
        let sheet = target.objects()?[0].id;
        let table = "<table><tr><td>1234,5</td><td>x</td></tr></table>";
        let head = "<google-sheets-html-origin></google-sheets-html-origin><p>menu</p>";
        let page = format!("{head}{table}<p>foot</p>");
        let inside = Some(head.len()..head.len() + table.len());
        let n = CellValue::Number;
        let text = |text: &str| CellValue::Text(text.to_owned());
        // A number that the sheet will write in another way than the page did is named.
        for (locale, expected, left_out) in [
            (Locale::DeDe, n(1234.5), 1),
            (Locale::EnUs, text("1234,5"), 0),
        ] {
            let held = target
                .run(html(&page, inside.clone(), locale))?
                .copied
                .unwrap();
            assert_eq!(held.left_out, left_out);
            target.run(Command::SelectTargets(vec![EditTarget::Cell(cell(
                sheet, 0, 0,
            ))]))?;
            target.run(Command::PasteClip(held.clip))?;
            assert_eq!(values(&mut target, 1, 2)?, [expected, text("x")]);
            target.run(Command::Undo)?;
        }
        Ok(())
    });
}

#[test]
fn an_empty_or_damaged_fragment_leaves_the_clip_before_it() {
    apart(|mut target, _| {
        start(&mut target, DOCX)?;
        let held = target.run(html("<b>kept</b>", None, Locale::EnUs))?.copied;
        let held = held.unwrap().clip;
        for command in [
            html("<p></p><script>alert(1)</script>", None, Locale::EnUs),
            Command::HoldRtf(b"{\\rtf1 }".to_vec()),
        ] {
            assert_eq!(target.run(command)?.copied, None);
        }
        let damaged = Command::HoldRtf(b"PK\x03\x04".to_vec());
        assert!(target.run(damaged).is_err());
        assert_eq!(
            target.ask(Query::ClipText(held))?,
            Answer::Text("kept".to_owned())
        );
        assert_eq!(
            target.ask(Query::ClipHtml(held + 1)).unwrap_err().code,
            ErrorCode::InvalidHandle
        );
        // Bytes outside the text name no content, so all of it counts.
        let held = target.run(html("<b>x</b>", Some(2..400), Locale::EnUs))?;
        let held = held.copied.unwrap().clip;
        let shown = Answer::Text("x".to_owned());
        assert_eq!(target.ask(Query::ClipText(held))?, shown);
        Ok(())
    });
}

/// A slide draws Chinese letters in the East Asian font of a run, so the chosen one has to be stored there too.
#[test]
fn a_chinese_font_chosen_on_a_slide_is_stored_for_chinese_letters() {
    apart(|mut source, _| {
        start(&mut source, PPTX)?;
        let slide = source.slides()?[0].id;
        source.edit(Command::Transaction(vec![Operation::InsertDrawing {
            slide: Some(slide),
            frame: frame(100_000, 100_000),
            figure: Figure::TextBox("A中b文".to_owned()),
        }]))?;
        let object = on_slide(&mut source)?.last().unwrap().id;
        let choose = |bytes, family: &str| Operation::FormatText {
            object,
            bytes,
            format: Format {
                font_family: Some(family.to_owned()),
                ..Format::default()
            },
        };
        source.edit(Command::Transaction(vec![
            choose(0..4, "KaiTi"),
            choose(4..5, "Georgia"),
        ]))?;
        source.run(Command::SelectTargets(vec![object.into_target()]))?;
        let report = source.run(Command::Copy)?.copied.unwrap();
        let file = content(&source.host.take_clip(source.document, report.clip)?);
        let file = String::from_utf8_lossy(&file);
        for (font, expected) in [
            (r#"<a:latin typeface="KaiTi""#, true),
            (r#"<a:ea typeface="KaiTi""#, true),
            (r#"<a:latin typeface="Georgia""#, true),
            (r#"<a:ea typeface="Georgia""#, false),
        ] {
            assert_eq!(file.contains(font), expected, "{font}");
        }
        Ok(())
    });
}

/// Text from elsewhere takes the fonts of the slide for every script and keeps what stands out in it.
#[test]
fn chinese_text_pasted_on_a_slide_takes_the_fonts_of_the_slide() {
    apart(|mut target, _| {
        start(&mut target, PPTX)?;
        let source = r#"<p style="font-family: KaiTi"><b>中文</b> text</p>"#;
        let held = target.run(html(source, None, Locale::EnUs))?;
        target.run(Command::PasteClip(held.copied.unwrap().clip))?;
        let pasted = on_slide(&mut target)?.last().unwrap().id.into_target();
        assert!(target.text(pasted)?.starts_with("中文 text"));
        target.run(Command::SelectTargets(vec![pasted]))?;
        let report = target.run(Command::Copy)?.copied.unwrap();
        let file = content(&target.host.take_clip(target.document, report.clip)?);
        let file = String::from_utf8_lossy(&file);
        assert!(file.contains("中文") && file.contains(r#" b="1""#));
        assert!(!file.contains("KaiTi"));
        Ok(())
    });
}
