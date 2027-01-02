//! Changes that cover paragraph ends and reach over several paragraphs.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Crop, Document, Drawing, EditTarget, Format, ListLevel, ListSuffix, Marker, Model, ModelError,
    Numbering, Object, ObjectId, Picture, PictureData, PriorParagraph, ReviewDecision, Revision,
    RevisionId, RevisionKind, Shape, Snapshot, Table, TextFormat, UnreadContent, UnreadKind,
    UnreadPlace, review_end, review_parts,
};

type Result<T> = std::result::Result<T, ModelError>;

fn insertion(text: &str, end: bool, author: &str) -> Result<Revision> {
    Ok(Revision {
        id: RevisionId::new()?,
        bytes: 0..text.len(),
        end,
        removed: Vec::new(),
        author: author.into(),
        created_unix_ms: Some(10),
        kind: RevisionKind::Insertion,
    })
}

/// Three paragraphs, where one insertion covers the first two with their ends.
fn document() -> Result<(Document, Vec<ObjectId>)> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    for (text, end) in [("AA", true), ("BB", true), ("CC", false)] {
        let id = model.insert(Object::Paragraph(text.into()))?;
        ids.push(id);
        if end {
            model.record_revisions(id, vec![insertion(text, true, "A")?])?;
        }
    }
    Ok((Document::new(model)?, ids))
}

fn text(snapshot: &Snapshot) -> Result<Vec<&str>> {
    let model = snapshot.model();
    let order = model.order().iter();
    order
        .map(|&id| EditTarget::Object(id).text(model))
        .collect()
}

fn entries(snapshot: &Snapshot, id: ObjectId) -> Result<Vec<RevisionId>> {
    Ok(snapshot
        .model()
        .revisions(id)?
        .iter()
        .map(|r| r.id)
        .collect())
}

#[test]
fn one_entry_keeps_one_id_and_is_decided_in_all_its_paragraphs() -> Result<()> {
    let (doc, ids) = document()?;
    let start = doc.snapshot()?;
    let key = entries(&start, ids[0])?;
    assert_eq!(key.len(), 1);
    assert_eq!(key, entries(&start, ids[1])?);
    let accepted = doc.review(start.version(), Some(key[0]), ReviewDecision::Accept)?;
    assert_eq!(text(&accepted)?, ["AA", "BB", "CC"]);
    assert!(entries(&accepted, ids[1])?.is_empty());
    let start = doc.undo(accepted.version())?;
    let rejected = doc.review(start.version(), Some(key[0]), ReviewDecision::Reject)?;
    assert_eq!(text(&rejected)?, ["CC"]);
    assert_eq!(rejected.model().order(), [ids[0]]);
    let joined: Vec<_> = rejected
        .model()
        .joined_paragraphs(ids[0])?
        .iter()
        .map(|piece| (piece.id, piece.at))
        .collect();
    assert_eq!(joined, [(ids[1], 0), (ids[2], 0)]);
    let back = doc.undo(rejected.version())?;
    assert_eq!(text(&back)?, ["AA", "BB", "CC"]);
    assert_eq!(entries(&back, ids[1])?, key);
    Ok(())
}

#[test]
fn plain_text_divides_an_entry_and_every_later_part_gets_the_new_id() -> Result<()> {
    let (doc, ids) = document()?;
    let start = doc.snapshot()?;
    let key = entries(&start, ids[0])?[0];
    let typed = doc.edit(start.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(ids[0]), &[(1..1, "-")])
    })?;
    typed.model().validate_revisions()?;
    let first = entries(&typed, ids[0])?;
    assert_eq!((first.len(), first[0]), (2, key));
    assert_eq!(entries(&typed, ids[1])?, [first[1]]);
    // Text at the start of the second paragraph ends the entry there.
    let again = doc.edit(typed.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(ids[1]), &[(0..0, "-")])
    })?;
    again.model().validate_revisions()?;
    let second = entries(&again, ids[1])?;
    assert_eq!(second.len(), 1);
    assert!(!entries(&again, ids[0])?.contains(&second[0]));
    let rejected = doc.review(again.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&rejected)?, ["--CC"]);
    Ok(())
}

#[test]
fn ends_are_checked_like_every_other_range() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("AA".into()))?;
    let next = model.insert(Object::Paragraph("BB".into()))?;
    let end = insertion("AA", true, "A")?;
    for invalid in [
        // An end stands behind all text.
        vec![Revision {
            bytes: 0..1,
            ..end.clone()
        }],
        vec![Revision {
            bytes: 2..2,
            kind: RevisionKind::formatting(Vec::new()),
            ..end.clone()
        }],
        vec![
            end.clone(),
            Revision {
                bytes: 2..2,
                ..insertion("", true, "B")?
            },
        ],
    ] {
        assert_eq!(
            model.record_revisions(first, invalid),
            Err(ModelError::InvalidLocation)
        );
    }
    model.record_revisions(first, vec![end.clone()])?;
    // The same author goes on with the entry, whatever id the reader gave.
    model.record_revisions(next, vec![insertion("BB", false, "A")?])?;
    assert_eq!(model.revisions(next)?[0].id, end.id);
    assert_eq!(
        review_end(model.revisions(first)?).inserted.map(|m| m.id),
        Some(end.id)
    );
    model.validate_revisions()?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let other = doc.edit(start.version(), |tx| {
        tx.track_text(next, 0..0, "x", "B", Some(10)).map(drop)
    })?;
    // Another author between the two halves makes them two entries.
    let keys = entries(&other, next)?;
    assert_eq!(keys.len(), 2);
    assert!(!keys.contains(&end.id));
    other.model().validate_revisions()
}

/// Places are bytes of the final text. The second number of `Remove` lies in the second paragraph.
enum Edit {
    Enter(usize),
    Remove(usize, usize, &'static str),
}
use Edit::{Enter, Remove};

/// What Word 16.0.20625 shows after each edit, with its list of changes, and after all changes
/// were accepted and rejected. The numbers behind the texts are indents.
#[rustfmt::skip]
const WORD: &[(&str, Edit, &str, &str, &str, &str)] = &[
    ("plain", Enter(0), " 300 | AABB 300 | CCDD 600", "1 0-1 me", " 300 | AABB 300 | CCDD 600", "AABB 300 | CCDD 600"),
    ("plain", Enter(2), "AA 300 | BB 300 | CCDD 600", "1 2-3 me", "AA 300 | BB 300 | CCDD 600", "AABB 300 | CCDD 600"),
    ("plain", Enter(4), "AABB 300 |  300 | CCDD 600", "1 4-5 me", "AABB 300 |  300 | CCDD 600", "AABB 300 | CCDD 600"),
    ("format", Enter(0), " 300 | AABB 300 | CCDD 600", "1 0-1 me | 10 1-6 First", " 300 | AABB 300 | CCDD 600", "AABB 900 | CCDD 600"),
    ("format", Enter(2), "AA 300 | BB 300 | CCDD 600", "1 2-3 me | 10 3-6 First", "AA 300 | BB 300 | CCDD 600", "AABB 900 | CCDD 600"),
    ("format", Enter(4), "AABB 300 |  300 | CCDD 600", "1 4-5 me | 10 5-6 First", "AABB 300 |  300 | CCDD 600", "AABB 900 | CCDD 600"),
    ("inserted", Enter(0), " 300 | AABB 300 | CCDD 600", "1 0-1 me | 1 1-5 First", " 300 | AABB 300 | CCDD 600", " 300 | CCDD 600"),
    ("inserted", Enter(2), "AA 300 | BB 300 | CCDD 600", "1 0-2 First | 1 2-3 me | 1 3-5 First", "AA 300 | BB 300 | CCDD 600", " 300 | CCDD 600"),
    ("inserted", Enter(4), "AABB 300 |  300 | CCDD 600", "1 0-4 First | 1 4-5 me", "AABB 300 |  300 | CCDD 600", " 300 | CCDD 600"),
    ("end-inserted", Enter(0), " 300 | AABB 300 | CCDD 600", "1 0-1 me | 1 5-6 First", " 300 | AABB 300 | CCDD 600", "AABBCCDD 600"),
    ("end-inserted", Enter(2), "AA 300 | BB 300 | CCDD 600", "1 2-3 me | 1 5-6 First", "AA 300 | BB 300 | CCDD 600", "AABBCCDD 600"),
    ("end-inserted", Enter(4), "AABB 300 |  300 | CCDD 600", "1 4-5 me | 1 5-6 First", "AABB 300 |  300 | CCDD 600", "AABBCCDD 600"),
    ("end-removed", Enter(0), " 300 | AABB 300 | CCDD 600", "1 0-1 me | 2 5-6 First", " 300 | AABBCCDD 600", "AABB 300 | CCDD 600"),
    ("end-removed", Enter(2), "AA 300 | BB 300 | CCDD 600", "1 2-3 me | 2 5-6 First", "AA 300 | BBCCDD 600", "AABB 300 | CCDD 600"),
    ("end-removed", Enter(4), "AABB 300 |  300 | CCDD 600", "1 5-6 me | 2 4-5 First", "AABB 300 | CCDD 600", "AABB 300 | CCDD 600"),
    ("removed", Enter(0), " 300 | AAxxBB 300 | CCDD 600", "1 0-1 me | 2 3-5 First", " 300 | AABB 300 | CCDD 600", "AAxxBB 300 | CCDD 600"),
    ("removed", Enter(2), "AAxx 300 | BB 300 | CCDD 600", "1 4-5 me | 2 2-4 First", "AA 300 | BB 300 | CCDD 600", "AAxxBB 300 | CCDD 600"),
    ("plain", Remove(4, 0, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 4-5 me", "AABBCCDD 300", "AABB 300 | CCDD 600"),
    ("plain", Remove(2, 2, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 2-7 me", "AADD 300", "AABB 300 | CCDD 600"),
    ("plain", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 7-8 me | 10 5-11 me | 2 2-7 me", "AAzDD 300", "AABB 300 | CCDD 600"),
    ("same-format", Remove(4, 0, ""), "AABB 300 | CCDD 300", "2 4-5 me", "AABBCCDD 300", "AABB 300 | CCDD 300"),
    ("same-format", Remove(2, 2, ""), "AABB 300 | CCDD 300", "2 2-7 me", "AADD 300", "AABB 300 | CCDD 300"),
    ("same-format", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 7-8 me | 2 2-7 me", "AAzDD 300", "AABB 300 | CCDD 300"),
    ("format", Remove(4, 0, ""), "AABB 300 | CCDD 300", "10 0-5 First | 10 5-10 me | 2 4-5 me", "AABBCCDD 300", "AABB 900 | CCDD 600"),
    ("format", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 7-8 me | 10 0-5 First | 10 5-11 me | 2 2-7 me", "AAzDD 300", "AABB 900 | CCDD 600"),
    ("next-format", Remove(4, 0, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 4-5 me", "AABBCCDD 300", "AABB 300 | CCDD 900"),
    ("next-format", Remove(2, 2, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 2-7 me", "AADD 300", "AABB 300 | CCDD 900"),
    ("next-format", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 7-8 me | 10 5-11 me | 2 2-7 me", "AAzDD 300", "AABB 300 | CCDD 900"),
    ("inserted", Remove(4, 0, ""), "AABB 300 | CCDD 300", "1 0-4 First | 10 5-10 me | 2 4-5 me", "AABBCCDD 300", " 300 | CCDD 600"),
    ("inserted", Remove(2, 2, ""), "AABB 300 | CCDD 300", "1 0-4 First | 10 5-10 me | 2 2-7 me", "AADD 300", " 300 | CCDD 600"),
    ("inserted", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 0-4 First | 1 7-8 me | 10 5-11 me | 2 2-7 me", "AAzDD 300", " 300 | CCDD 600"),
    ("end-inserted", Remove(4, 0, ""), "AABB 300 | CCDD 300", "1 4-5 First | 10 5-10 me | 2 4-5 me", "AABBCCDD 300", "AABBCCDD 600"),
    ("end-inserted", Remove(2, 2, ""), "AABB 300 | CCDD 300", "1 4-5 First | 10 5-10 me | 2 2-7 me", "AADD 300", "AABBCCDD 600"),
    ("end-inserted", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 4-5 First | 1 7-8 me | 10 5-11 me | 2 2-7 me", "AAzDD 300", "AABBCCDD 600"),
    ("end-removed", Remove(4, 0, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 4-5 me", "AABBCCDD 300", "AABB 300 | CCDD 600"),
    ("end-removed", Remove(2, 2, ""), "AABB 300 | CCDD 300", "10 5-10 me | 2 2-7 me", "AADD 300", "AABB 300 | CCDD 600"),
    ("end-removed", Remove(2, 2, "z"), "AABB 300 | CCzDD 300", "1 7-8 me | 10 5-11 me | 2 2-7 me", "AAzDD 300", "AABB 300 | CCDD 600"),
    ("plain", Remove(0, 0, ""), "AABB 300 | CCDD 600", "2 0-5 me", "CCDD 600", "AABB 300 | CCDD 600"),
];

fn change(bytes: std::ops::Range<usize>, end: bool, kind: RevisionKind) -> Result<Revision> {
    Ok(Revision {
        bytes,
        kind,
        ..insertion("", end, "First")?
    })
}

fn prior(start: i32) -> RevisionKind {
    let mut previous = PriorParagraph::default();
    previous.flow.start = Some(start);
    RevisionKind::Paragraph {
        previous: Box::new(previous),
    }
}

fn changed_mark() -> RevisionKind {
    RevisionKind::Formatting {
        previous: Vec::new(),
        mark: Some(Format {
            italic: Some(true),
            ..Format::default()
        }),
    }
}

fn prepared(name: &str) -> Result<(Document, [ObjectId; 2])> {
    let mut model = Model::default();
    let mut add = |text: &str, start: i32, revisions: Vec<Revision>| -> Result<ObjectId> {
        let id = model.insert(Object::Paragraph(text.into()))?;
        let mut props = model.paragraph_properties(id)?.clone();
        props.flow.start = Some(start);
        model.set_paragraph_properties(id, props)?;
        model.record_revisions(id, revisions)?;
        Ok(id)
    };
    let removed = |text: &str| RevisionKind::Deletion {
        text: text.into(),
        formats: Vec::new(),
    };
    let first = match name {
        "format" => vec![change(0..0, false, prior(900))?],
        "inserted" => vec![change(0..4, false, RevisionKind::Insertion)?],
        "removed" => vec![change(2..2, false, removed("xx"))?],
        "removed-first" => vec![change(0..0, false, removed("xx"))?],
        "removed-last" => vec![change(4..4, false, removed("xx"))?],
        "removed-all" => vec![change(0..0, true, removed("xxxx"))?],
        "format-empty" => vec![change(0..0, false, prior(900))?],
        "format-removed-first" => vec![
            change(0..0, false, prior(900))?,
            change(0..0, false, removed("xx"))?,
        ],
        "mark-format" => vec![change(4..4, false, changed_mark())?],
        "end-inserted" => vec![change(4..4, true, RevisionKind::Insertion)?],
        "end-removed" => vec![change(4..4, true, removed(""))?],
        _ => Vec::new(),
    };
    let second = match name {
        "next-format" => vec![change(0..0, false, prior(900))?],
        _ => Vec::new(),
    };
    let start = if name == "same-format" { 300 } else { 600 };
    let text = match name {
        "removed-all" | "format-empty" => "",
        _ => "AABB",
    };
    let ids = [add(text, 300, first)?, add("CCDD", start, second)?];
    add("EE", 0, Vec::new())?;
    Ok((Document::new(model)?, ids))
}

/// The paragraphs with their indents, and the list of changes in Word's places.
fn shown(model: &Model) -> Result<(String, BTreeSet<String>)> {
    let (mut lines, mut list) = (Vec::new(), BTreeMap::new());
    let mut at = 0;
    for &id in model.order() {
        let revisions = model.revisions(id)?;
        let text = EditTarget::Object(id).text(model)?;
        let (start, mut line) = (at, String::new());
        let mut cover = |id: RevisionId, kind: u8, author: &str, from: usize, to: usize| {
            let entry = list.entry((id, kind));
            entry.or_insert((from, to, author.to_owned())).1 = to;
        };
        for part in review_parts(text, model.text_formats(id)?, revisions) {
            let next = at + part.text.len();
            let moved = part.arrived();
            let inserted = part.inserted.as_ref().filter(|mark| !mark.moved);
            for (mark, kind) in [(moved, 15), (inserted, 1), (part.removed.as_ref(), 2)] {
                if let Some(mark) = mark {
                    let kind = if mark.moved && kind == 2 { 14 } else { kind };
                    cover(mark.id, kind, &mark.author, at, next);
                }
            }
            line.push_str(&part.text);
            at = next;
        }
        let end = review_end(revisions);
        for (mark, kind) in [(&end.inserted, 1), (&end.removed, 2)] {
            if let Some(mark) = mark {
                cover(mark.id, kind, &mark.author, at, at + 1);
            }
        }
        at += 1;
        for revision in revisions {
            match revision.kind {
                RevisionKind::Paragraph { .. } => {
                    cover(revision.id, 10, &revision.author, start, at);
                }
                RevisionKind::Formatting { mark: Some(_), .. } => {
                    cover(revision.id, 3, &revision.author, at - 1, at);
                }
                _ => {}
            }
        }
        let indent = model.paragraph_properties(id)?.flow.start.unwrap_or(0);
        lines.push(format!("{line} {indent}"));
    }
    assert_eq!(lines.pop().as_deref(), Some("EE 0"));
    let list = list.into_iter();
    let list = list.map(|((_, kind), (from, to, author))| format!("{kind} {from}-{to} {author}"));
    Ok((lines.join(" | "), list.collect()))
}

#[test]
fn enter_and_removed_ends_over_open_changes_give_what_word_gives() -> Result<()> {
    for (name, edit, now, list, accepted, rejected) in WORD {
        let (doc, [first, second]) = prepared(name)?;
        let start = doc.snapshot()?;
        let before = shown(start.model())?;
        let (label, next) = match *edit {
            Enter(at) => (
                format!("{name} enter {at}"),
                doc.track_split(start.version(), first, at, "me", Some(20)),
            ),
            Remove(from, to, text) => (
                format!("{name} remove {from} {to} {text:?}"),
                doc.edit(start.version(), |tx| {
                    let place = tx.track_removal((first, from), (second, to), "me", Some(20))?;
                    if !text.is_empty() {
                        tx.track_text(place.0, place.1..place.1, text, "me", Some(20))?;
                    }
                    Ok(())
                }),
            ),
        };
        let next = next.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        next.model().validate_revisions()?;
        let list: BTreeSet<_> = list.split(" | ").map(str::to_owned).collect();
        assert_eq!(shown(next.model())?, (now.to_string(), list), "{label}");
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            let now = doc.snapshot()?;
            let decided = doc.review(now.version(), None, decision)?;
            let found = shown(decided.model())?;
            assert_eq!(
                found,
                (expected.to_string(), BTreeSet::new()),
                "{label} {decision:?}"
            );
            doc.undo(decided.version())?;
        }
        let edited = doc.snapshot()?;
        let undone = doc.undo(edited.version())?;
        assert_eq!(shown(undone.model())?, before, "{label}");
    }
    Ok(())
}

#[test]
fn an_end_that_the_same_author_inserted_goes_away_at_once() -> Result<()> {
    let (doc, [first, _]) = prepared("plain")?;
    let start = doc.snapshot()?;
    let split = doc.track_split(start.version(), first, 2, "me", Some(20))?;
    let next = split.model().order()[1];
    let joined = doc.track_removal(split.version(), (first, 2), (next, 0), "me", Some(20))?;
    assert_eq!(shown(joined.model())?, shown(start.model())?);
    // The first format stays, and the one of the other paragraph is the earlier one.
    let split = doc.undo(joined.version())?;
    let indented = doc.edit(split.version(), |tx| {
        let mut props = tx.model().paragraph_properties(next)?.clone();
        props.flow.start = Some(1000);
        tx.set_paragraph_properties(next, props)
    })?;
    let joined = doc.track_removal(indented.version(), (first, 2), (next, 0), "me", Some(20))?;
    let (text, list) = shown(joined.model())?;
    assert_eq!(text, "AABB 300 | CCDD 600");
    assert_eq!(list, BTreeSet::from(["10 0-5 me".to_owned()]));
    let rejected = doc.review(joined.version(), None, ReviewDecision::Reject)?;
    assert_eq!(shown(rejected.model())?.0, "AABB 1000 | CCDD 600");
    Ok(())
}

#[test]
fn pictures_and_unread_content_go_with_their_text_when_paragraphs_join() -> Result<()> {
    const DOT: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    let picture = || -> Result<Object> {
        Ok(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 1000,
            height_emu: 1000,
            shape: Shape::Picture(Picture {
                data: PictureData::new(DOT.into(), 1, 1)?,
                crop: Crop::default(),
                alt_text: String::new(),
            }),
        }))
    };
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("AA".into()))?;
    let second = model.insert(Object::Paragraph("BB".into()))?;
    let anchored = model.insert(picture()?)?;
    model.set_picture_anchor(anchored, second, 0)?;
    model.record_unread(UnreadContent {
        kind: UnreadKind::Table,
        place: UnreadPlace::Inside(second),
        part: "body.xml".into(),
        bytes: 3..9,
        size: [0, 0],
        flows: false,
    })?;
    model.record_revisions(first, vec![change(2..2, true, RevisionKind::Insertion)?])?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let joined = doc.review(start.version(), None, ReviewDecision::Reject)?;
    assert_eq!(EditTarget::Object(first).text(joined.model())?, "AABB");
    assert_eq!(joined.model().picture_anchor(anchored)?, Some((first, 2)));
    assert_eq!(joined.model().unread()[0].place, UnreadPlace::Inside(first));
    let start = doc.undo(joined.version())?;
    let accepted = doc.review(start.version(), None, ReviewDecision::Accept)?;
    // A new paragraph before one of the file gives its text to that one.
    let typed = doc.edit(accepted.version(), |tx| {
        let rear = tx.track_split(second, 0, "me", Some(20))?;
        let front = tx.model().order()[1];
        assert_eq!(rear, second);
        tx.replace(front, Object::Paragraph("x".into()))?;
        let other = tx.insert(picture()?)?;
        tx.set_picture_anchor(other, front, 1)?;
        tx.move_to(other, 2)
    })?;
    let other = typed.model().order()[2];
    let joined = doc.review(typed.version(), None, ReviewDecision::Reject)?;
    assert_eq!(joined.model().order(), [first, second, other, anchored]);
    assert_eq!(joined.model().picture_anchor(other)?, Some((second, 1)));
    assert_eq!(joined.model().picture_anchor(anchored)?, Some((second, 1)));
    assert_eq!(
        joined.model().unread()[0].place,
        UnreadPlace::Inside(second)
    );
    Ok(())
}

#[test]
fn a_divided_paragraph_starts_its_list_once_and_marks_the_front_end_like_its_text() -> Result<()> {
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("AABB".into()))?;
    let mut props = model.paragraph_properties(id)?.clone();
    props.flow.numbering = Some(Numbering {
        instance: "1".into(),
        levels: [ListLevel {
            marker: Marker::Bullet,
            pattern: "-".into(),
            start: 1,
            restart_after: None,
            suffix: ListSuffix::Tab,
            alignment: None,
            tab: None,
            format: Format::default(),
            indent: Some(0),
            first_line: Some(0),
        }]
        .into(),
        level: 0,
        restart: Some(5),
    });
    model.set_paragraph_properties(id, props)?;
    model.record_text_formats(
        id,
        &[TextFormat {
            bytes: 0..2,
            format: bold.clone(),
        }],
    )?;
    let doc = Document::new(model)?;
    for (at, front) in [(2, &bold), (4, &Format::default())] {
        let start = doc.snapshot()?;
        let split = doc.track_split(start.version(), id, at, "me", Some(20))?;
        let model = split.model();
        let found = |index: usize| -> Result<(Format, Option<u32>)> {
            let props = model.paragraph_properties(model.order()[index])?;
            let list = props.flow.numbering.as_ref();
            Ok((props.mark.clone(), list.and_then(|list| list.restart)))
        };
        assert_eq!(found(0)?, (front.clone(), Some(5)));
        assert_eq!(found(1)?, (Format::default(), None));
        doc.undo(split.version())?;
    }
    Ok(())
}

#[test]
fn a_block_between_two_paragraphs_of_one_entry_divides_it() -> Result<()> {
    for kind in 0..3 {
        let (doc, ids) = document()?;
        let start = doc.snapshot()?;
        let key = entries(&start, ids[0])?;
        let edited = doc.edit(start.version(), |tx| match kind {
            0 | 1 => {
                let block = if kind == 0 {
                    Object::Paragraph("new".into())
                } else {
                    Object::Table(Table::new(1, 1)?)
                };
                let new = tx.insert(block)?;
                tx.move_to(new, 1)
            }
            _ => tx.move_to(ids[2], 1),
        })?;
        edited.model().validate_revisions()?;
        assert_eq!(entries(&edited, ids[0])?, key);
        let second = entries(&edited, ids[1])?;
        assert!(second.len() == 1 && second != key, "{kind}");
        // Each half is decided alone now.
        let rejected = doc.review(edited.version(), Some(second[0]), ReviewDecision::Reject)?;
        assert_eq!(entries(&rejected, ids[0])?, key);
        let back = doc.undo(rejected.version())?;
        let back = doc.undo(back.version())?;
        assert_eq!(entries(&back, ids[1])?, key);
    }
    Ok(())
}

#[test]
fn enter_behind_a_removed_end_leaves_the_removal_of_the_next_text_on_its_own() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("AABB".into()))?;
    let second = model.insert(Object::Paragraph("DD".into()))?;
    let removed = |text: &str| RevisionKind::Deletion {
        text: text.into(),
        formats: Vec::new(),
    };
    model.record_revisions(first, vec![change(4..4, true, removed(""))?])?;
    model.record_revisions(second, vec![change(0..0, false, removed("CC"))?])?;
    model.insert(Object::Paragraph("EE".into()))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert_eq!(entries(&start, first)?, entries(&start, second)?);
    let split = doc.track_split(start.version(), first, 4, "me", Some(20))?;
    split.model().validate_revisions()?;
    let list = ["2 4-5 First", "1 5-6 me", "2 6-8 First"].map(str::to_owned);
    assert_eq!(shown(split.model())?.1, BTreeSet::from(list));
    Ok(())
}

/// What Word 16.0.20625 shows after Enter with tracking off: source, byte, paragraphs with their
/// indents, list of changes, and the paragraphs after all changes were accepted and rejected.
#[rustfmt::skip]
const PLAIN_ENTER: &[(&str, usize, &str, &str, &str, &str)] = &[
    ("removed", 0, " 300 | AAxxBB 300 | CCDD 600", "2 3-5 First", " 300 | AABB 300 | CCDD 600", " 300 | AAxxBB 300 | CCDD 600"),
    ("removed", 2, "AAxx 300 | BB 300 | CCDD 600", "2 2-4 First", "AA 300 | BB 300 | CCDD 600", "AAxx 300 | BB 300 | CCDD 600"),
    ("removed", 4, "AAxxBB 300 |  300 | CCDD 600", "2 2-4 First", "AABB 300 |  300 | CCDD 600", "AAxxBB 300 |  300 | CCDD 600"),
    ("removed-first", 0, " 300 | xxAABB 300 | CCDD 600", "2 1-3 First", " 300 | AABB 300 | CCDD 600", " 300 | xxAABB 300 | CCDD 600"),
    ("removed-first", 2, "xxAA 300 | BB 300 | CCDD 600", "2 0-2 First", "AA 300 | BB 300 | CCDD 600", "xxAA 300 | BB 300 | CCDD 600"),
    ("removed-last", 2, "AA 300 | BBxx 300 | CCDD 600", "2 5-7 First", "AA 300 | BB 300 | CCDD 600", "AA 300 | BBxx 300 | CCDD 600"),
    ("removed-last", 4, "AABBxx 300 |  300 | CCDD 600", "2 4-6 First", "AABB 300 |  300 | CCDD 600", "AABBxx 300 |  300 | CCDD 600"),
    ("removed-all", 0, " 300 | xxxx 300 | CCDD 600", "2 1-6 First", " 300 | CCDD 600", " 300 | xxxx 300 | CCDD 600"),
    ("inserted", 0, " 300 | AABB 300 | CCDD 600", "1 1-5 First", " 300 | AABB 300 | CCDD 600", " 300 |  300 | CCDD 600"),
    ("inserted", 2, "AA 300 | BB 300 | CCDD 600", "1 0-2 First | 1 3-5 First", "AA 300 | BB 300 | CCDD 600", " 300 |  300 | CCDD 600"),
    ("inserted", 4, "AABB 300 |  300 | CCDD 600", "1 0-4 First", "AABB 300 |  300 | CCDD 600", " 300 |  300 | CCDD 600"),
    ("format", 0, " 300 | AABB 300 | CCDD 600", "10 1-6 First", " 300 | AABB 300 | CCDD 600", " 300 | AABB 900 | CCDD 600"),
    ("format", 2, "AA 300 | BB 300 | CCDD 600", "", "AA 300 | BB 300 | CCDD 600", "AA 300 | BB 300 | CCDD 600"),
    ("format", 4, "AABB 300 |  300 | CCDD 600", "", "AABB 300 |  300 | CCDD 600", "AABB 300 |  300 | CCDD 600"),
    ("format-empty", 0, " 300 |  300 | CCDD 600", "10 1-2 First", " 300 |  300 | CCDD 600", " 300 |  900 | CCDD 600"),
    ("format-removed-first", 0, " 300 | xxAABB 300 | CCDD 600", "10 1-8 First | 2 1-3 First", " 300 | AABB 300 | CCDD 600", " 300 | xxAABB 900 | CCDD 600"),
    ("format-removed-first", 2, "xxAA 300 | BB 300 | CCDD 600", "2 0-2 First", "AA 300 | BB 300 | CCDD 600", "xxAA 300 | BB 300 | CCDD 600"),
    ("mark-format", 0, " 300 | AABB 300 | CCDD 600", "3 5-6 First", " 300 | AABB 300 | CCDD 600", " 300 | AABB 300 | CCDD 600"),
    ("mark-format", 2, "AA 300 | BB 300 | CCDD 600", "3 5-6 First", "AA 300 | BB 300 | CCDD 600", "AA 300 | BB 300 | CCDD 600"),
    ("mark-format", 4, "AABB 300 |  300 | CCDD 600", "3 5-6 First", "AABB 300 |  300 | CCDD 600", "AABB 300 |  300 | CCDD 600"),
    ("end-inserted", 2, "AA 300 | BB 300 | CCDD 600", "1 5-6 First", "AA 300 | BB 300 | CCDD 600", "AA 300 | BBCCDD 600"),
];

#[test]
fn enter_without_tracking_divides_open_changes_as_word_does() -> Result<()> {
    for (name, at, now, list, accepted, rejected) in PLAIN_ENTER {
        let (doc, [first, _]) = prepared(name)?;
        let start = doc.snapshot()?;
        let before = shown(start.model())?;
        let split = doc.edit(start.version(), |tx| {
            tx.split_paragraph(first, *at).map(drop)
        });
        let split = split.unwrap_or_else(|error| panic!("{name} {at}: {error:?}"));
        split.model().validate_revisions()?;
        let list = list.split(" | ").filter(|entry| !entry.is_empty());
        let list: BTreeSet<_> = list.map(str::to_owned).collect();
        let open = !list.is_empty();
        assert_eq!(
            shown(split.model())?,
            (now.to_string(), list),
            "{name} {at}"
        );
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            if open {
                let now = doc.snapshot()?;
                let decided = doc.review(now.version(), None, decision)?;
                assert_eq!(
                    shown(decided.model())?.0,
                    *expected,
                    "{name} {at} {decision:?}"
                );
                doc.undo(decided.version())?;
            }
        }
        let edited = doc.snapshot()?;
        let undone = doc.undo(edited.version())?;
        assert_eq!(shown(undone.model())?, before, "{name} {at}");
    }
    Ok(())
}

/// Bytes of the final text of the second paragraph, where the moved text stands at 5..12.
enum Typed {
    Plain(std::ops::Range<usize>, &'static str),
    Tracked(std::ops::Range<usize>, &'static str),
}
use Typed::{Plain, Tracked};

type State = (&'static str, &'static str);

/// What Word 16.0.20625 shows after an edit at the destination of moved text: all text with its list
/// of changes, then both after everything was accepted and rejected, and after only the move was.
#[rustfmt::skip]
const IN_MOVED: &[(Typed, &str, &str, State, State, State, State)] = &[
    (Plain(8..8, "x"), "One twotwo three | Four twoxtwo five", "14 4-11 First | 15 22-30 First", ("One three | Four twoxtwo five", ""), ("One twoxtwo three | Four five", ""), ("One three | Four twoxtwo five", ""), ("One twoxtwo three | Four five", "")),
    (Plain(6..8, ""), "One twotwo three | Four ttwo five", "14 4-11 First | 15 22-27 First", ("One three | Four ttwo five", ""), ("One ttwo three | Four five", ""), ("One three | Four ttwo five", ""), ("One ttwo three | Four five", "")),
    (Plain(5..12, ""), "One twotwo three | Four five", "2 4-11 First", ("One three | Four five", ""), ("One twotwo three | Four five", ""), ("", ""), ("", "")),
    (Plain(5..5, "x"), "One twotwo three | Four xtwotwo five", "14 4-11 First | 15 23-30 First", ("One three | Four xtwotwo five", ""), ("One twotwo three | Four xfive", ""), ("One three | Four xtwotwo five", ""), ("One twotwo three | Four xfive", "")),
    (Plain(12..12, "x"), "One twotwo three | Four twotwo xfive", "14 4-11 First | 15 22-29 First", ("One three | Four twotwo xfive", ""), ("One twotwo three | Four xfive", ""), ("One three | Four twotwo xfive", ""), ("One twotwo three | Four xfive", "")),
    (Tracked(8..8, "x"), "One twotwo three | Four twoxtwo five", "1 25-26 me | 14 4-11 First | 15 22-30 First", ("One three | Four twoxtwo five", ""), ("One twotwo three | Four five", ""), ("One three | Four twoxtwo five", "1 18-19 me"), ("One twoxtwo three | Four five", "1 7-8 me")),
    (Tracked(6..8, ""), "One twotwo three | Four twotwo five", "14 4-11 First | 15 22-29 First | 2 23-25 me", ("One three | Four ttwo five", ""), ("One twotwo three | Four five", ""), ("One three | Four twotwo five", "2 16-18 me"), ("One twotwo three | Four five", "2 5-7 me")),
    (Tracked(2..14, ""), "One twotwo three | Four twotwo five", "14 4-11 First | 15 22-29 First | 2 19-31 me", ("One three | Fove", ""), ("One twotwo three | Four five", ""), ("One three | Four twotwo five", "2 12-24 me"), ("One twotwo three | Four five", "2 19-24 me | 2 4-11 me")),
];

#[test]
fn moved_text_is_edited_and_goes_back_as_it_is_now() -> Result<()> {
    let plain = |state: &Snapshot| -> Result<(String, String)> {
        let (text, list) = shown(state.model())?;
        let text: Vec<_> = text
            .split(" | ")
            .map(|line| line.trim_end_matches(" 0"))
            .collect();
        let list: Vec<_> = list.into_iter().collect();
        Ok((text.join(" | "), list.join(" | ")))
    };
    let owned = |(text, list): State| (text.to_owned(), list.to_owned());
    for (edit, text, list, accepted, rejected, arrived, returned) in IN_MOVED {
        let mut model = Model::default();
        let first = model.insert(Object::Paragraph("One twotwo three".into()))?;
        let second = model.insert(Object::Paragraph("Four five".into()))?;
        model.insert(Object::Paragraph("EE".into()))?;
        let doc = Document::new(model)?;
        let start = doc.snapshot()?;
        let moved = doc.track_move(start.version(), first, 4..11, (second, 5), "First", None)?;
        let before = plain(&moved)?;
        let key = moved.model().revisions(second)?[0].id;
        let target = EditTarget::Object(second);
        let edited = doc.edit(moved.version(), |tx| match edit {
            Plain(bytes, text) => tx.replace_utf8(target, &[(bytes.clone(), text)]),
            Tracked(bytes, text) => tx
                .track_text(second, bytes.clone(), text, "me", None)
                .map(drop),
        });
        let edited = edited.unwrap_or_else(|error| panic!("{text}: {error:?}"));
        edited.model().validate_revisions()?;
        assert_eq!(plain(&edited)?, owned((text, list)));
        for (chosen, decision, expected) in [
            (None, ReviewDecision::Accept, accepted),
            (None, ReviewDecision::Reject, rejected),
            (Some(key), ReviewDecision::Accept, arrived),
            (Some(key), ReviewDecision::Reject, returned),
        ] {
            if expected.0.is_empty() {
                // Nothing is left at the destination, so the move is not in the list any more.
                continue;
            }
            let now = doc.snapshot()?;
            let decided = doc.review(now.version(), chosen, decision);
            let decided = decided.unwrap_or_else(|error| panic!("{text} {decision:?}: {error:?}"));
            assert_eq!(plain(&decided)?, owned(*expected), "{text} {decision:?}");
            doc.undo(decided.version())?;
        }
        let now = doc.snapshot()?;
        assert_eq!(plain(&doc.undo(now.version())?)?, before);
    }
    Ok(())
}
