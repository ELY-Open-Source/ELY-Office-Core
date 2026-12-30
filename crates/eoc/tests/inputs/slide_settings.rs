use super::*;
use eoc_model::{Countdown, Scoreboard, SlideSettings, TimerEnding, TimerSound, TimerSpot};

const SCORE: &str = r#"{"name":"1","path":"1.xlsx","sheet":"Sheet1"}"#;
const TIMER: &str = r#"{"ahead":true,"at":[0.25,0.5],"ending":"balloons","id":3,"seconds":90,"sound":"fanfare","spot":"corner"}"#;
const MARK: &[u8] = b"ElyShow\n";

fn score() -> SlideSettings {
    SlideSettings {
        score: Some(Scoreboard {
            path: Some("1.xlsx".into()),
            name: "1".into(),
            sheet: "Sheet1".into(),
        }),
        timer: None,
    }
}

fn timer() -> SlideSettings {
    SlideSettings {
        score: None,
        timer: Some(Countdown {
            id: 3,
            seconds: 90,
            spot: TimerSpot::Corner,
            at: Some([0.25, 0.5]),
            ahead: true,
            ending: TimerEnding::Balloons,
            sound: TimerSound::Fanfare,
        }),
    }
}

fn record(index: usize, score: &str, timer: &str) -> String {
    format!(r#"{{"score":{score},"slide":{index},"timer":{timer}}}"#)
}

fn held(records: &[String]) -> Vec<u8> {
    let json = format!(r#"{{"slides":[{}],"version":1}}"#, records.join(","));
    [MARK, json.as_bytes()].concat()
}

fn attach(mut bytes: Vec<u8>, comment: &[u8]) -> Vec<u8> {
    let end = bytes.len();
    assert_eq!(&bytes[end - 22..end - 18], b"PK\x05\x06");
    assert_eq!(&bytes[end - 2..], &[0, 0]);
    bytes[end - 2..].copy_from_slice(&u16::try_from(comment.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(comment);
    bytes
}

fn check_tail(bytes: &[u8], records: &[String]) -> Result<()> {
    let expected = if records.is_empty() {
        Vec::new()
    } else {
        held(records)
    };
    let archive = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(archive.comment(), expected.as_slice());
    assert!(bytes.ends_with(&expected));
    Ok(())
}

fn presentations() -> impl Iterator<Item = FileFormat> {
    formats().filter(|f| matches!(f, Pptx(_) | Odp(_)))
}

fn pptx(blank: &[u8], first: &[u8]) -> Result<Vec<u8>> {
    let main = "ppt/presentation.xml";
    let links = "ppt/_rels/presentation.xml.rels";
    let types = "[Content_Types].xml";
    let slide = "ppt/slides/slide1.xml";
    let layout = part(first, "ppt/slides/_rels/slide1.xml.rels")?;
    let presentation = part(first, main)?.replace(
        "</p:sldIdLst>",
        r#"<p:sldId id="257" r:id="rId4"/><p:sldId id="258" r:id="rId5"/></p:sldIdLst>"#,
    );
    let relationships = part(first, links)?;
    let tree = roxmltree::Document::parse(&relationships).map_err(|_| Error::InvalidXml)?;
    let kind = tree
        .descendants()
        .find(|n| n.attribute("Id") == Some("rId2"))
        .and_then(|n| n.attribute("Type"))
        .ok_or(Error::InvalidXml)?;
    let rels = relationships.replace("</Relationships>", &format!(
        r#"<Relationship Id="rId4" Type="{kind}" Target="slides/slide2.xml"/><Relationship Id="rId5" Type="{kind}" Target="slides/slide3.xml"/></Relationships>"#));
    let content_type = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
    let declarations = part(first, types)?.replace("</Types>", &format!(
        r#"<Override PartName="/ppt/slides/slide2.xml" ContentType="{content_type}"/><Override PartName="/ppt/slides/slide3.xml" ContentType="{content_type}"/></Types>"#));
    let second = part(blank, slide)?.replace("Slide 1", "2");
    let third = part(first, slide)?
        .replace("Slide 1", "3")
        .replace(ORIGINAL, REVISED);
    with_parts(
        first,
        &[
            (main, presentation.as_bytes()),
            (links, rels.as_bytes()),
            (types, declarations.as_bytes()),
            ("ppt/slides/slide2.xml", second.as_bytes()),
            ("ppt/slides/slide3.xml", third.as_bytes()),
            ("ppt/slides/_rels/slide2.xml.rels", layout.as_bytes()),
            ("ppt/slides/_rels/slide3.xml.rels", layout.as_bytes()),
        ],
    )
}

fn odp(first: &[u8]) -> Result<Vec<u8>> {
    let content = part(first, "content.xml")?;
    let doc = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
    let page = doc
        .descendants()
        .find(|n| n.has_tag_name("page"))
        .ok_or(Error::InvalidXml)?;
    let second = r#"<draw:page draw:name="2" draw:master-page-name="Default"/>"#;
    let third = content[page.range()]
        .replace("Slide 1", "3")
        .replace(ORIGINAL, REVISED);
    let mut updated = content.clone();
    updated.insert_str(page.range().end, &format!("{second}{third}"));
    with_parts(first, &[("content.xml", updated.as_bytes())])
}

fn deck(format: FileFormat) -> Result<Vec<u8>> {
    let (blank, first) = blank_and_first(format, ORIGINAL)?;
    match format {
        Pptx(_) => pptx(&blank, &first),
        Odp(_) => odp(&first),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn configured_deck(format: FileFormat) -> Result<Vec<u8>> {
    let comment = held(&[record(0, SCORE, "null"), record(1, "null", TIMER)]);
    Ok(attach(deck(format)?, &comment))
}

pub(super) fn pages(snapshot: &Snapshot, order: &[u8]) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.slides().len(), order.len());
    let mut boxes = model.order().iter().copied();
    for (&slide, &number) in model.slides().iter().zip(order) {
        let (settings, text) = match number {
            1 => (score(), Some(ORIGINAL)),
            2 => (timer(), None),
            3 => (SlideSettings::default(), Some(REVISED)),
            _ => unreachable!(),
        };
        assert_eq!(model.slide_settings(slide)?, &settings);
        if let Some(text) = text {
            let id = boxes.next().ok_or(Error::InvalidPackage)?;
            assert_eq!(model.slide_of(id)?, Some(slide));
            assert_eq!(model.object(id)?, &object(Show, text)?);
        }
    }
    assert_eq!(boxes.next(), None);
    Ok(())
}

fn physical_order(bytes: &[u8], format: FileFormat, order: &[u8]) -> Result<()> {
    let (path, element) = match format {
        Pptx(_) => ("ppt/presentation.xml", "sldId"),
        Odp(_) => ("content.xml", "page"),
        _ => return Err(Error::Unsupported),
    };
    let xml = part(bytes, path)?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let mut actual = tree.descendants().filter(|node| node.has_tag_name(element));
    for &number in order {
        let node = actual.next().ok_or(Error::InvalidSlideIndex)?;
        if matches!(format, Pptx(_)) {
            let id = (255 + u16::from(number)).to_string();
            assert_eq!(node.attribute("id"), Some(id.as_str()));
        } else {
            let name = if number == 1 {
                "Slide 1".into()
            } else {
                number.to_string()
            };
            let draw = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
            assert_eq!(node.attribute((draw, "name")), Some(name.as_str()));
        }
    }
    assert!(actual.next().is_none());
    Ok(())
}

fn saved(bytes: &[u8], format: FileFormat, order: &[u8], records: &[String]) -> Result<()> {
    physical_order(bytes, format, order)?;
    check_tail(bytes, records)?;
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(format));
    package.check_show_comment()?;
    assert!(!doc.is_modified()?);
    pages(&doc.snapshot()?, order)
}

#[test]
fn real_page_moves_and_deletion_follow_undo_redo_and_reopen() -> Result<()> {
    for format in presentations() {
        let bytes = configured_deck(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        session.check_show_comment(id)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        pages(&initial, &[1, 2, 3])?;
        let &[first, blank, last] = initial.model().slides() else {
            return Err(Error::InvalidSlideIndex);
        };
        let moved = doc.edit(initial.version(), |tx| tx.move_slide(last, 0))?;
        assert_eq!(moved.model().slides(), &[last, first, blank]);
        let deleted = doc.edit(moved.version(), |tx| tx.remove_slide(first))?;
        assert_eq!(deleted.model().slides(), &[last, blank]);
        assert_eq!(
            deleted.model().slide_settings(first),
            Err(ModelError::MissingSlide(first))
        );
        let restored = doc.undo(deleted.version())?;
        assert_eq!(restored.content_id(), moved.content_id());
        let original = doc.undo(restored.version())?;
        assert_eq!(original.model().slides(), &[first, blank, last]);
        assert!(!doc.is_modified()?);
        let again = doc.redo(original.version())?;
        let final_deck = doc.redo(again.version())?;
        assert_eq!(final_deck.content_id(), deleted.content_id());
        assert!(doc.is_modified()?);
        for snapshot in [&moved, &restored, &again] {
            pages(snapshot, &[3, 1, 2])?;
            saved(
                &session.encode(snapshot, SaveTarget::NewFile)?,
                format,
                &[3, 1, 2],
                &[record(1, SCORE, "null"), record(2, "null", TIMER)],
            )?;
        }
        for snapshot in [&initial, &original] {
            saved(
                &session.encode(snapshot, SaveTarget::NewFile)?,
                format,
                &[1, 2, 3],
                &[record(0, SCORE, "null"), record(1, "null", TIMER)],
            )?;
        }
        pages(&deleted, &[3, 2])?;
        let output = session.encode(&final_deck, SaveTarget::NewFile)?;
        saved(&output, format, &[3, 2], &[record(1, "null", TIMER)])?;
        session.close(id)?;
        let reopened = session.open_bytes(&output)?;
        session.check_show_comment(reopened)?;
        let loaded = session.document(reopened)?.snapshot()?;
        pages(&loaded, &[3, 2])?;
        let empty = loaded.model().slides()[1];
        let remaining = session
            .document(reopened)?
            .edit(loaded.version(), |tx| tx.remove_slide(empty))?;
        saved(
            &session.encode(&remaining, SaveTarget::NewFile)?,
            format,
            &[3],
            &[],
        )?;
        session.close(reopened)?;
    }
    Ok(())
}

#[test]
fn later_blank_page_has_its_own_timer_without_a_text_box() -> Result<()> {
    for format in [Pptx(Strict), Odp(OdfVersion::V1_4Extended)] {
        let mut session = Session::default();
        let id = session.open_first_bytes(&configured_deck(format)?, 1)?;
        session.check_show_comment(id)?;
        let first = session.document(id)?.snapshot()?;
        pages(&first, &[1])?;
        let slide = first.model().slides()[0];
        let mut prior = first;
        for count in [2, 3] {
            let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
            session.publish_load(id, batch)?;
            let progress = session.load_progress(id)?.body;
            assert_eq!((progress.loaded, progress.total), (count, 3));
            assert_eq!(
                session.encode(&prior, SaveTarget::NewFile),
                Err(Error::Incomplete)
            );
            let current = session.document(id)?.snapshot()?;
            assert_eq!(
                &current.model().slides()[..count - 1],
                prior.model().slides()
            );
            pages(&current, &[1, 2, 3][..count])?;
            prior = current;
        }
        assert_eq!(prior.model().slides()[0], slide);
        assert!(session.prepare_load(id, 1)?.is_none());
        let blank = prior.model().slides()[1];
        let moved = session
            .document(id)?
            .edit(prior.version(), |tx| tx.move_slide(blank, 0))?;
        assert_eq!(moved.model().order(), prior.model().order());
        saved(
            &session.encode(&moved, SaveTarget::NewFile)?,
            format,
            &[2, 1, 3],
            &[record(0, "null", TIMER), record(1, SCORE, "null")],
        )?;
    }
    Ok(())
}

#[test]
fn settings_only_change_after_capture_keeps_the_newer_snapshot_dirty() -> Result<()> {
    for format in presentations() {
        let (_, input) = blank_and_first(format, ORIGINAL)?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let slide = start.model().slides()[0];
        let text = start.model().order()[0];
        let captured = doc.edit(start.version(), |tx| tx.set_slide_settings(slide, timer()))?;
        assert!(doc.is_modified()?);
        let combined = SlideSettings {
            timer: timer().timer,
            ..score()
        };
        let changed = doc.edit(captured.version(), |tx| {
            tx.set_slide_settings(slide, combined.clone())
        })?;
        assert_ne!(captured.content_id(), changed.content_id());
        let old = session.encode(&captured, SaveTarget::NewFile)?;
        doc.mark_saved(&captured)?;
        assert!(doc.is_modified()?);
        assert_eq!(doc.saved_revision()?, captured.version().revision);
        let undone = doc.undo(changed.version())?;
        assert!(!doc.is_modified()?);
        assert_eq!(undone.model().slide_settings(slide)?, &timer());
        let redone = doc.redo(undone.version())?;
        assert!(doc.is_modified()?);
        let revised = object(Show, REVISED)?;
        let edited = doc.edit(redone.version(), |tx| tx.replace(text, revised))?;
        let new = session.encode(&edited, SaveTarget::NewFile)?;
        check_tail(&old, &[record(0, "null", TIMER)])?;
        check_tail(&new, &[record(0, SCORE, TIMER)])?;
        session.close(id)?;
        for (bytes, value, settings) in [(&old, ORIGINAL, timer()), (&new, REVISED, combined)] {
            let reopened = session.open_bytes(bytes)?;
            session.check_show_comment(reopened)?;
            let snapshot = session.document(reopened)?.snapshot()?;
            check_contents(&snapshot, Show, Some(value))?;
            let model = snapshot.model();
            let slide = model.slides()[0];
            assert_eq!(model.slide_settings(slide)?, &settings);
            assert_eq!(model.slide_of(model.order()[0])?, Some(slide));
            session.close(reopened)?;
        }
    }
    Ok(())
}

#[test]
fn two_boxes_on_one_slide_share_one_record_not_two_indices() -> Result<()> {
    for format in presentations() {
        let (_, first) = blank_and_first(format, ORIGINAL)?;
        let (package, doc) = Package::open(&attach(first, &held(&[record(0, SCORE, "null")])))?;
        let start = doc.snapshot()?;
        let original = start.model().order()[0];
        let slide = start.model().slides()[0];
        let revised = object(Show, REVISED)?;
        let both = doc.edit(start.version(), |tx| {
            let other = tx.duplicate(original)?;
            tx.replace(other, revised)?;
            tx.move_to(other, 0)?;
            tx.set_slide_settings(slide, timer())
        })?;
        let bytes = package.encode(&both)?;
        check_tail(&bytes, &[record(0, "null", TIMER)])?;
        let (reopened, document) = Package::open(&bytes)?;
        reopened.check_show_comment()?;
        let snapshot = document.snapshot()?;
        let model = snapshot.model();
        assert_eq!(model.slides().len(), 1);
        assert_eq!(model.order().len(), 2);
        let slide = model.slides()[0];
        assert_eq!(model.slide_settings(slide)?, &timer());
        for (&id, text) in model.order().iter().zip([REVISED, ORIGINAL]) {
            assert_eq!(model.slide_of(id)?, Some(slide));
            assert_eq!(model.object(id)?, &object(Show, text)?);
        }
    }
    Ok(())
}

#[test]
fn damaged_records_allow_browsing_but_not_even_an_unchanged_save() -> Result<()> {
    let bad = Error::InvalidShowComment;
    let index = Error::InvalidSlideIndex;
    let cases = [
        (b"ElyShow\r\n{}".to_vec(), bad),
        (b"ElyShow\n\xff".to_vec(), bad),
        (b"ElyShow\n{\"version\":2,\"slides\":[]}".to_vec(), bad),
        (held(&[record(1, SCORE, "null")]), index),
        (
            held(&[record(0, SCORE, "null"), record(0, "null", TIMER)]),
            index,
        ),
    ];
    for format in presentations() {
        let (_, first) = blank_and_first(format, ORIGINAL)?;
        for (comment, expected) in &cases {
            let bytes = attach(first.clone(), comment);
            let (package, doc) = Package::open(&bytes)?;
            let before = doc.snapshot()?;
            check_contents(&before, Show, Some(ORIGINAL))?;
            assert_eq!(package.check_show_comment(), Err(*expected));
            assert_eq!(package.encode(&before), Err(*expected));
            assert!(!doc.is_modified()?);
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let snapshot = session.document(id)?.snapshot()?;
            assert_eq!(session.check_show_comment(id), Err(*expected));
            check_contents(&snapshot, Show, Some(ORIGINAL))?;
            let model = snapshot.model();
            assert_eq!(
                model.slide_settings(model.slides()[0])?,
                &SlideSettings::default()
            );
            assert_eq!(
                session.encode(&snapshot, SaveTarget::NewFile),
                Err(*expected)
            );
            session.close(id)?;
        }
    }
    Ok(())
}

#[test]
fn opaque_foreign_bytes_survive_a_move_and_a_rejected_overwrite() -> Result<()> {
    let comment = b"\xff\0\x80\xfe";
    for format in presentations() {
        let bytes = attach(deck(format)?, comment);
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        session.check_show_comment(id)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let slide = start.model().slides()[2];
        let moved = doc.edit(start.version(), |tx| tx.move_slide(slide, 0))?;
        let conflict = doc.edit(moved.version(), |tx| tx.set_slide_settings(slide, timer()))?;
        assert_eq!(
            session.encode(&conflict, SaveTarget::NewFile),
            Err(Error::ShowCommentConflict)
        );
        assert_eq!(doc.snapshot()?.model().slide_settings(slide)?, &timer());
        assert!(doc.is_modified()?);
        let restored = doc.undo(conflict.version())?;
        let output = session.encode(&restored, SaveTarget::NewFile)?;
        physical_order(&output, format, &[3, 1, 2])?;
        assert_eq!(ZipArchive::new(Cursor::new(&output))?.comment(), comment);
        session.close(id)?;
        let reopened = session.open_bytes(&output)?;
        session.check_show_comment(reopened)?;
        let snapshot = session.document(reopened)?.snapshot()?;
        for &id in snapshot.model().slides() {
            assert_eq!(
                snapshot.model().slide_settings(id)?,
                &SlideSettings::default()
            );
        }
        session.close(reopened)?;
    }
    Ok(())
}

#[test]
fn zip_capacity_includes_the_marker_and_all_json_bytes() -> Result<()> {
    let expected = held(&[record(0, SCORE, "null")]);
    let remaining = usize::from(u16::MAX) - expected.len();
    let name = "1".repeat(remaining + 1);
    let full = SCORE.replace(r#""name":"1""#, &format!(r#""name":"{name}""#));
    let record = record(0, &full, "null");
    assert_eq!(
        held(std::slice::from_ref(&record)).len(),
        usize::from(u16::MAX)
    );
    for format in presentations() {
        let (package, doc) = Package::create(format)?;
        let initial = doc.snapshot()?;
        let slide = initial.model().slides()[0];
        let mut settings = score();
        settings.score.as_mut().unwrap().name.clone_from(&name);
        let fits = doc.edit(initial.version(), |tx| {
            tx.set_slide_settings(slide, settings.clone())
        })?;
        settings.score.as_mut().unwrap().name.push('1');
        let too_long = doc.edit(fits.version(), |tx| tx.set_slide_settings(slide, settings))?;
        assert_eq!(package.encode(&too_long), Err(Error::ShowCommentLimit));
        assert!(doc.is_modified()?);
        let output = package.encode(&fits)?;
        check_tail(&output, std::slice::from_ref(&record))?;
        let (reopened, read) = Package::open(&output)?;
        reopened.check_show_comment()?;
        let snapshot = read.snapshot()?;
        check_contents(&snapshot, Show, None)?;
        let model = snapshot.model();
        assert_eq!(
            model.slide_settings(model.slides()[0])?,
            fits.model().slide_settings(slide)?
        );
    }
    Ok(())
}

#[test]
fn duplicate_timer_on_unloaded_page_is_not_partially_installed() -> Result<()> {
    let comment = held(&[record(0, "null", TIMER), record(2, "null", TIMER)]);
    for format in [Pptx(Transitional), Odp(OdfVersion::V1_2)] {
        let bytes = attach(deck(format)?, &comment);
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.check_show_comment(id),
            Err(Error::InvalidShowComment)
        );
        let first = session.document(id)?.snapshot()?;
        let slide = first.model().slides()[0];
        assert_eq!(
            first.model().slide_settings(slide)?,
            &SlideSettings::default()
        );
        let batch = session.prepare_load(id, 2)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        let complete = session.document(id)?.snapshot()?;
        assert_eq!(complete.model().slides().len(), 3);
        assert_eq!(
            session.encode(&complete, SaveTarget::NewFile),
            Err(Error::InvalidShowComment)
        );
        session.close(id)?;
    }
    Ok(())
}

fn converted_page(page: roxmltree::Node<'_, '_>, shape: &str, text: &str) -> Result<u8> {
    let mut shapes = page.descendants().filter(|n| n.has_tag_name(shape));
    let Some(frame) = shapes.next() else {
        return Ok(2);
    };
    assert!(shapes.next().is_none());
    let mut lines = frame.descendants().filter(|n| n.has_tag_name(text));
    let value = lines.next().and_then(|n| n.text());
    assert!(lines.next().is_none());
    match value {
        Some(ORIGINAL) => Ok(1),
        Some(REVISED) => Ok(3),
        _ => Err(Error::InvalidXml),
    }
}

fn converted_order(bytes: &[u8], target: FileFormat) -> Result<Vec<u8>> {
    let mut order = Vec::new();
    match target {
        Pptx(class) => {
            let rel = match class {
                Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
                Transitional => {
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
                }
            };
            let kind = format!("{rel}/slide");
            let main = part(bytes, "ppt/presentation.xml")?;
            let links = part(bytes, "ppt/_rels/presentation.xml.rels")?;
            let doc = roxmltree::Document::parse(&main).map_err(|_| Error::InvalidXml)?;
            let rels = roxmltree::Document::parse(&links).map_err(|_| Error::InvalidXml)?;
            for slot in doc.descendants().filter(|n| n.has_tag_name("sldId")) {
                let id = slot.attribute((rel, "id")).ok_or(Error::InvalidXml)?;
                let path = rels
                    .descendants()
                    .find(|n| {
                        n.has_tag_name((RELS, "Relationship"))
                            && n.attribute("Id") == Some(id)
                            && n.attribute("Type") == Some(kind.as_str())
                    })
                    .and_then(|n| n.attribute("Target"))
                    .ok_or(Error::InvalidPackage)?;
                let xml = part(bytes, path.trim_start_matches('/'))?;
                let page = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
                order.push(converted_page(page.root_element(), "sp", "t")?);
            }
        }
        Odp(_) => {
            let draw = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
            let content = part(bytes, "content.xml")?;
            let doc = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
            for page in doc.descendants().filter(|n| n.has_tag_name((draw, "page"))) {
                order.push(converted_page(page, "frame", "p")?);
            }
        }
        _ => return Err(Error::Unsupported),
    }
    Ok(order)
}

fn converted_deck(plan: &eoc::Conversion<'_>, order: &[u8], records: &[String]) -> Result<()> {
    use eoc::ConversionSubject::Markup;

    assert!(plan.differences().iter().any(|change| {
        change.effect == eoc::ConversionEffect::Discard
            && matches!(&change.subject, Markup { name, .. } if name == "name")
    }));
    assert!(plan.requires_confirmation());
    assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
    let output = plan.encode_confirmed()?;
    assert_eq!(converted_order(&output, plan.target())?, order);
    check_tail(&output, records)?;
    let mut session = Session::default();
    let id = session.open_bytes(&output)?;
    assert_eq!(session.input(id)?, Input::Document(plan.target()));
    session.check_show_comment(id)?;
    let document = session.document(id)?;
    assert!(!document.is_modified()? && !document.is_read_only());
    let snapshot = document.snapshot()?;
    if records.is_empty() {
        let model = snapshot.model();
        assert_eq!(model.slides().len(), order.len());
        for &slide in model.slides() {
            assert_eq!(model.slide_settings(slide)?, &SlideSettings::default());
        }
    } else {
        pages(&snapshot, order)?;
    }
    session.close(id)?;
    Ok(())
}

#[test]
fn conversion_binds_show_records_to_the_reviewed_page_order() -> Result<()> {
    for source in presentations() {
        let mut session = Session::default();
        let id = session.open_bytes(&configured_deck(source)?)?;
        session.check_show_comment(id)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        pages(&initial, &[1, 2, 3])?;
        let &[first, blank, last] = initial.model().slides() else {
            return Err(Error::InvalidSlideIndex);
        };
        let moved = doc.edit(initial.version(), |tx| tx.move_slide(last, 0))?;
        let deleted = doc.edit(moved.version(), |tx| tx.remove_slide(first))?;
        let restored = doc.undo(deleted.version())?;
        let original = doc.undo(restored.version())?;
        let cleared = doc.edit(original.version(), |tx| {
            tx.set_slide_settings(first, SlideSettings::default())?;
            tx.set_slide_settings(blank, SlideSettings::default())
        })?;
        let from_pptx = matches!(source, Pptx(_));
        for target in presentations().filter(|f| matches!(f, Pptx(_)) != from_pptx) {
            for snapshot in [&moved, &restored] {
                let plan = session.plan_conversion(snapshot, target)?;
                assert_eq!(plan.target(), target);
                assert_eq!(plan.snapshot().version(), snapshot.version());
                converted_deck(
                    &plan,
                    &[3, 1, 2],
                    &[record(1, SCORE, "null"), record(2, "null", TIMER)],
                )?;
            }
            converted_deck(
                &session.plan_conversion(&deleted, target)?,
                &[3, 2],
                &[record(1, "null", TIMER)],
            )?;
            converted_deck(
                &session.plan_conversion(&original, target)?,
                &[1, 2, 3],
                &[record(0, SCORE, "null"), record(1, "null", TIMER)],
            )?;
            converted_deck(&session.plan_conversion(&cleared, target)?, &[1, 2, 3], &[])?;
        }
        assert_eq!(doc.snapshot()?.version(), cleared.version());
        assert!(doc.is_modified()?);
        session.close(id)?;
    }
    Ok(())
}

#[test]
fn ppsx_requires_an_explicit_editable_pptx_copy_after_full_load() -> Result<()> {
    for class in [Strict, Transitional] {
        let format = Pptx(class);
        let original = configured_deck(format)?;
        let path = "[Content_Types].xml";
        let change = part(&original, path)?.replace(
            ".presentationml.presentation.main+xml",
            ".presentationml.slideshow.main+xml",
        );
        assert!(change.contains(".slideshow.main+xml"));
        let bytes = with_parts(&original, &[(path, change.as_bytes())])?;
        let probe = eoc_io::probe(&bytes, Some("ppsx"))?;
        assert_eq!(probe.input, Input::Slideshow(class));
        assert!(probe.read_only && !probe.extension_conflict);
        assert!(eoc_io::probe(&bytes, Some("pptx"))?.extension_conflict);
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(session.edit_slideshow(id).err(), Some(Error::Incomplete));
        let batch = session.prepare_load(id, 2)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        let frozen = session.document(id)?;
        let view = frozen.snapshot()?;
        assert!(frozen.is_read_only());
        assert_eq!(
            frozen
                .edit(view.version(), |tx| tx
                    .remove_slide(view.model().slides()[0]))
                .err(),
            Some(ModelError::ReadOnly)
        );
        pages(&view, &[1, 2, 3])?;
        assert_eq!(
            session.encode(&view, SaveTarget::NewFile).err(),
            Some(Error::ReadOnly)
        );
        let other = session.edit_slideshow(id)?;
        assert_ne!(id, other);
        assert_eq!(session.input(other)?, Input::Document(format));
        assert_eq!(
            session.edit_slideshow(other).err(),
            Some(Error::Unsupported)
        );
        let doc = session.document(other)?;
        assert!(!doc.is_read_only());
        let initial = doc.snapshot()?;
        pages(&initial, &[1, 2, 3])?;
        assert_ne!(view.model().slides()[0], initial.model().slides()[0]);
        let edited = doc.edit(initial.version(), |tx| {
            tx.move_slide(initial.model().slides()[2], 0)
        })?;
        pages(&edited, &[3, 1, 2])?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(
            eoc_io::probe(&saved, Some("pptx"))?.input,
            Input::Document(format)
        );
        let read = Package::open(&saved)?.1.snapshot()?;
        pages(&read, &[3, 1, 2])?;
        pages(&session.document(id)?.snapshot()?, &[1, 2, 3])?;
        assert_eq!(session.input(id)?, Input::Slideshow(class));
        assert_eq!(session.part(id, path)?, change.as_bytes());
    }
    Ok(())
}
