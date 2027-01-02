//! Tracked changes as Word writes them, with attributes and properties that the model does not know.
use super::*;
use eoc_model::{Document, EditTarget, Snapshot};

const DATE: &str =
    r#"w:author="Author" w:date="2026-12-31T21:21:00Z" w16du:dateUtc="2027-01-01T02:21:00Z""#;
/// Stands for every property that the model does not hold. Word keeps this text animation in the
/// file but has not shown it for many versions, so the model has no reason to learn it.
const KEPT: &str = r#"<w:rPr><w:effect w:val="shimmer"/></w:rPr>"#;
const HINT: &str = r#"<w:rPr><w:rFonts w:hint="eastAsia"/></w:rPr>"#;
/// The final text of `body`, where the changes stand at 0..11, 21 and 21..30.
const TEXT: &str = "新增 new The quick fox jumps";

fn inserted() -> String {
    format!(
        r#"<w:r w:rsidR="00A2">{HINT}<w:t>新增</w:t></w:r><w:r><w:t xml:space="preserve"> new </w:t></w:r>"#
    )
}

fn insertion() -> String {
    format!(r#"<w:ins w:id="0" {DATE}>{}</w:ins>"#, inserted())
}

fn removed(tag: &str) -> String {
    format!(r#"<w:r w:rsidDel="00A4">{KEPT}<w:{tag} xml:space="preserve">brown </w:{tag}></w:r>"#)
}

fn deletion() -> String {
    format!(r#"<w:del w:id="1" {DATE}>{}</w:del>"#, removed("delText"))
}

fn bold(id: u8) -> String {
    format!(r#"<w:rPr><w:b/><w:rPrChange w:id="{id}" {DATE}>{KEPT}</w:rPrChange></w:rPr>"#)
}

fn body() -> String {
    format!(
        r#"<w:p xmlns:w16du="urn:utc" w:rsidR="00A1"><w:pPr>{HINT}</w:pPr>{}<w:proofErr w:type="spellStart"/><w:r w:rsidRPr="00A3">{KEPT}<w:lastRenderedPageBreak/><w:t xml:space="preserve">The quick </w:t></w:r>{}<w:r>{}<w:lastRenderedPageBreak/><w:t>fox</w:t></w:r><w:r>{}<w:t xml:space="preserve"> jumps</w:t></w:r></w:p>"#,
        insertion(),
        deletion(),
        bold(2),
        bold(3)
    )
}

/// Saves what `change` makes of the paragraph and returns the new main part, which was read again.
fn save(
    parts: &Parts,
    change: impl FnOnce(&Document, &Snapshot, ObjectId) -> std::result::Result<Snapshot, ModelError>,
) -> Result<(String, Snapshot)> {
    let (book, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let next = change(&doc, &start, id)?;
    let (copy, again) = Package::open(&book.encode(&next)?)?;
    let found = again.snapshot()?;
    let key = found.model().order()[0];
    assert_eq!(
        model_text(found.model(), key)?,
        model_text(next.model(), id)?
    );
    Ok((part(&copy, MAIN)?.to_owned(), found))
}

#[test]
fn changes_with_unknown_attributes_are_shown_and_decided_one_by_one() -> Result<()> {
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body())?;
        let source = parts.text(MAIN)?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        assert_eq!(model_text(start.model(), id)?, TEXT);
        assert_eq!(start.model().capability(id)?, Capability::Editable);
        // The two runs of one change of format are one change.
        let found: Vec<_> = start
            .model()
            .revisions(id)?
            .iter()
            .map(|r| r.bytes.clone())
            .collect();
        assert_eq!(found, [0..11, 21..21, 21..30]);
        let accept = |index: usize| match index {
            0 => source.replace(&insertion(), &inserted()),
            1 => source.replace(&deletion(), ""),
            _ => source
                .replace(&bold(2), "<w:rPr><w:b/></w:rPr>")
                .replace(&bold(3), "<w:rPr><w:b/></w:rPr>"),
        };
        let reject = |index: usize| match index {
            0 => source.replace(&insertion(), ""),
            1 => source.replace(&deletion(), &removed("t")),
            _ => source.replace(&bold(2), KEPT).replace(&bold(3), KEPT),
        };
        for index in 0..3 {
            for (decision, expected) in [
                (ReviewDecision::Accept, accept(index)),
                (ReviewDecision::Reject, reject(index)),
            ] {
                let (xml, after) = save(&parts, |doc, start, id| {
                    let change = start.model().revisions(id)?[index].id;
                    doc.review(start.version(), Some(change), decision)
                })?;
                assert_ne!(xml, source);
                assert_eq!(xml, expected);
                let id = after.model().order()[0];
                assert_eq!(after.model().revisions(id)?.len(), 2);
            }
        }
    }
    Ok(())
}

#[test]
fn all_changes_are_rejected_together_after_more_text_was_typed() -> Result<()> {
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body())?;
        let (xml, after) = save(&parts, |doc, start, id| {
            let typed = doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(14..14, "1")])
            })?;
            doc.review(typed.version(), None, ReviewDecision::Reject)
        })?;
        let id = after.model().order()[0];
        assert!(after.model().revisions(id)?.is_empty());
        assert_eq!(model_text(after.model(), id)?, "The1 quick brown fox jumps");
        let expected = parts
            .text(MAIN)?
            .replace(&insertion(), "")
            .replace(&deletion(), &removed("t"))
            .replace(&bold(2), KEPT)
            .replace(&bold(3), KEPT)
            .replace("The quick", "The1 quick");
        assert_eq!(xml, expected);
    }
    Ok(())
}

#[test]
fn typing_beside_changes_leaves_them_and_their_runs_alone() -> Result<()> {
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body())?;
        let source = parts.text(MAIN)?;
        let tail = r#" jumps</w:t></w:r>"#;
        let typed = r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">1</w:t></w:r>"#;
        for (at, expected) in [
            (14, source.replace("The quick", "The1 quick")),
            (30, source.replace(tail, &format!("{tail}{typed}"))),
        ] {
            let (xml, after) = save(&parts, |doc, start, id| {
                doc.edit(start.version(), |tx| {
                    tx.replace_utf8(EditTarget::Object(id), &[(at..at, "1")])
                })
            })?;
            assert_eq!(xml, expected);
            let id = after.model().order()[0];
            assert_eq!(after.model().revisions(id)?.len(), 3);
        }
    }
    Ok(())
}

#[test]
fn new_changes_take_the_properties_of_the_text_they_change() -> Result<()> {
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body())?;
        let (xml, after) = save(&parts, |doc, start, id| {
            let next = doc.track_text(start.version(), id, 15..20, "slow", AUTHOR, Some(TIME))?;
            let format = Format {
                italic: Some(true),
                ..Format::default()
            };
            doc.track_format(next.version(), id, 11..14, format, AUTHOR, Some(TIME))
        })?;
        // The space before the changed word and the one behind it each get a run.
        for (tag, text, count) in [("delText", "quick", 1), ("t", "slow", 1), ("t", " ", 2)] {
            let run = format!(
                r#"<w:r w:rsidRPr="00A3">{KEPT}<w:{tag} xml:space="preserve">{text}</w:{tag}></w:r>"#
            );
            assert_eq!(xml.matches(&run).count(), count, "{text} {xml}");
        }
        assert!(xml.contains(&format!("<w:rPr>{}</w:rPr></w:rPrChange>", inner_kept())));
        assert!(xml.contains(&insertion()) && xml.contains(&deletion()));
        let id = after.model().order()[0];
        let found: Vec<_> = after
            .model()
            .revisions(id)?
            .iter()
            .map(|r| (r.bytes.clone(), r.author.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (0..11, "Author"),
                (11..14, AUTHOR),
                (15..15, AUTHOR),
                (15..19, AUTHOR),
                (20..20, "Author"),
                (20..29, "Author"),
            ]
        );
    }
    Ok(())
}

fn inner_kept() -> &'static str {
    KEPT.trim_start_matches("<w:rPr>")
        .trim_end_matches("</w:rPr>")
}

#[test]
fn a_change_inside_a_link_is_decided_without_touching_the_link() -> Result<()> {
    for class in [Strict, Transitional] {
        let head = r#"<w:hyperlink w:anchor="Q" w:history="1"><w:r><w:t>A</w:t></w:r>"#;
        let run =
            r#"<w:r w:rsidR="00A2"><w:rPr><w:effect w:val="shimmer"/></w:rPr><w:t>B</w:t></w:r>"#;
        let link =
            format!(r#"{head}<w:ins w:id="7" w:author="Author">{run}</w:ins></w:hyperlink>"#);
        let parts = fixture(
            class,
            &format!(
                r#"<w:p><w:bookmarkStart w:id="4" w:name="Q"/>{link}<w:bookmarkEnd w:id="4"/></w:p>"#
            ),
        )?;
        let (xml, _) = save(&parts, |doc, start, _| {
            doc.review(start.version(), None, ReviewDecision::Accept)
        })?;
        let plain = format!("{head}{run}</w:hyperlink>");
        assert_eq!(xml, parts.text(MAIN)?.replace(&link, &plain));
    }
    Ok(())
}

#[test]
fn a_changed_paragraph_gets_back_every_property_it_had() -> Result<()> {
    let mark = format!(r#"<w:rPr><w:b/><w:rPrChange w:id="1" {DATE}>{KEPT}</w:rPrChange></w:rPr>"#);
    let prior = r#"<w:ind w:left="720"/><w:textAlignment w:val="top"/>"#;
    let change = format!(r#"<w:pPrChange w:id="2" {DATE}><w:pPr>{prior}</w:pPr></w:pPrChange>"#);
    let now = r#"<w:jc w:val="center"/><w:textAlignment w:val="bottom"/>"#;
    let run = r#"<w:r w:rsidR="00A2"><w:t>A</w:t></w:r>"#;
    let p = |inner: &str| {
        format!(r#"<w:p xmlns:w16du="urn:utc" w:rsidR="00A1"><w:pPr>{inner}</w:pPr>{run}</w:p>"#)
    };
    let body = p(&format!("{now}{mark}{change}"));
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body)?;
        for (selected, decision, expected) in [
            (
                None,
                ReviewDecision::Accept,
                format!("{now}<w:rPr><w:b/></w:rPr>"),
            ),
            (None, ReviewDecision::Reject, format!("{prior}{KEPT}")),
            (Some(0), ReviewDecision::Accept, format!("{now}{mark}")),
            (Some(0), ReviewDecision::Reject, format!("{prior}{mark}")),
            (
                Some(1),
                ReviewDecision::Accept,
                format!("{now}<w:rPr><w:b/></w:rPr>{change}"),
            ),
            (
                Some(1),
                ReviewDecision::Reject,
                format!("{now}{KEPT}{change}"),
            ),
        ] {
            let (xml, after) = save(&parts, |doc, start, id| {
                let changes = start.model().revisions(id)?;
                assert_eq!(changes.len(), 2);
                let one = selected.map(|index: usize| changes[index].id);
                doc.review(start.version(), one, decision)
            })?;
            assert_eq!(xml, parts.text(MAIN)?.replace(&body, &p(&expected)));
            let id = after.model().order()[0];
            let left = after.model().revisions(id)?.len();
            assert_eq!(left, if selected.is_some() { 1 } else { 0 });
        }
        // Text can be typed while the change is open.
        let (xml, _) = save(&parts, |doc, start, id| {
            doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(1..1, "1")])
            })
        })?;
        let typed = r#"<w:t xml:space="preserve">A1<"#;
        assert_eq!(xml, parts.text(MAIN)?.replace("<w:t>A<", typed));
    }
    Ok(())
}

/// The first paragraph of tests/fixtures/review/format-and-text.docx: one change of format over
/// plain and removed text, and one over plain and inserted text.
#[test]
fn overlapping_changes_of_word_are_listed_and_saved_one_by_one() -> Result<()> {
    let source = include_bytes!("../../../../../../tests/fixtures/review/format-and-text.docx");
    let (book, doc) = Package::open(source)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let list = |model: &Model, id| -> Result<Vec<(char, Range<usize>)>> {
        let changes = model.revisions(id)?.iter();
        Ok(changes
            .map(|r| {
                let kind = match r.kind {
                    RevisionKind::Insertion => 'i',
                    RevisionKind::Deletion { .. } => 'd',
                    RevisionKind::Formatting { .. } => 'f',
                    _ => '?',
                };
                (kind, r.bytes.clone())
            })
            .collect())
    };
    let before = [('f', 0..3), ('d', 2..2), ('f', 4..7), ('i', 5..8)];
    assert_eq!(list(start.model(), id)?, before);
    let xml = part(&book, MAIN)?;
    let count = |xml: &str, tag: &str| xml.matches(tag).count();
    assert_eq!(count(xml, "<w:rPrChange "), 5);
    // How many marks of changed format, insertions and deletions Word leaves for each decision.
    for (index, decision, formats, others, left) in [
        (
            0,
            ReviewDecision::Accept,
            2,
            2,
            vec![('d', 2..2), ('f', 4..7), ('i', 5..8)],
        ),
        (
            1,
            ReviewDecision::Accept,
            4,
            1,
            vec![('f', 0..3), ('f', 4..7), ('i', 5..8)],
        ),
        (
            2,
            ReviewDecision::Accept,
            3,
            2,
            vec![('f', 0..3), ('d', 2..2), ('i', 5..8)],
        ),
        (
            3,
            ReviewDecision::Accept,
            5,
            1,
            vec![('f', 0..3), ('d', 2..2), ('f', 4..7)],
        ),
        (
            0,
            ReviewDecision::Reject,
            2,
            2,
            vec![('d', 2..2), ('f', 4..7), ('i', 5..8)],
        ),
        (
            1,
            ReviewDecision::Reject,
            5,
            1,
            vec![('f', 0..5), ('f', 6..9), ('i', 7..10)],
        ),
        (
            2,
            ReviewDecision::Reject,
            3,
            2,
            vec![('f', 0..3), ('d', 2..2), ('i', 5..8)],
        ),
        (
            3,
            ReviewDecision::Reject,
            4,
            1,
            vec![('f', 0..3), ('d', 2..2), ('f', 4..5)],
        ),
    ] {
        let (book, doc) = Package::open(source)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let change = start.model().revisions(id)?[index].id;
        let decided = doc.review(start.version(), Some(change), decision)?;
        let (copy, again) = Package::open(&book.encode(&decided)?)?;
        let found = again.snapshot()?;
        let key = found.model().order()[0];
        assert_eq!(list(found.model(), key)?, left, "{index} {decision:?}");
        assert_eq!(
            model_text(found.model(), key)?,
            model_text(decided.model(), id)?
        );
        let xml = part(&copy, MAIN)?;
        assert_eq!(count(xml, "<w:rPrChange "), formats, "{index} {decision:?}");
        assert_eq!(count(xml, "<w:ins ") + count(xml, "<w:del "), others);
        let undone = doc.undo(decided.version())?;
        assert_eq!(list(undone.model(), id)?, before);
    }
    Ok(())
}

/// One colour over a bold and an italic run, in every division that was tried in Word.
#[test]
fn touching_format_changes_of_one_author_are_one_entry_whatever_their_time() -> Result<()> {
    let change = |id: u8, author: &str, time: &str, before: &str, colour: &str| {
        format!(
            r#"<w:r><w:rPr>{before}<w:color w:val="{colour}"/><w:rPrChange w:id="{id}" w:author="{author}" w:date="2026-12-31T{time}Z"><w:rPr>{before}</w:rPr></w:rPrChange></w:rPr><w:t>AB</w:t></w:r>"#
        )
    };
    let first = change(1, "First", "21:21:00", "<w:b/>", "FF0000");
    let whole = 1..5;
    for (between, author, time, colour, expected) in [
        (
            "",
            "First",
            "21:21:00",
            "FF0000",
            std::slice::from_ref(&whole),
        ),
        (
            "",
            "First",
            "21:22:00",
            "FF0000",
            std::slice::from_ref(&whole),
        ),
        (
            "",
            "First",
            "23:21:00",
            "FF0000",
            std::slice::from_ref(&whole),
        ),
        ("", "Second", "21:21:00", "FF0000", &[1..3, 3..5][..]),
        ("", "First", "21:21:00", "0000FF", &[1..3, 3..5][..]),
        (
            "<w:r><w:t>x</w:t></w:r>",
            "First",
            "21:21:00",
            "FF0000",
            &[1..3, 4..6][..],
        ),
    ] {
        let second = change(2, author, time, "<w:i/>", colour);
        let parts = fixture(
            Transitional,
            &format!("<w:p><w:r><w:t>0</w:t></w:r>{first}{between}{second}</w:p>"),
        )?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let changes = start.model().revisions(start.model().order()[0])?;
        let found: Vec<_> = changes.iter().map(|r| r.bytes.clone()).collect();
        assert_eq!(found, expected, "{author} {time} {colour}");
        let time = changes[0].created_unix_ms;
        // Text can be typed beside them, and every part keeps its own mark and time.
        let (xml, after) = save(&parts, |doc, start, id| {
            doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(1..1, "1")])
            })
        })?;
        assert!(xml.contains(&first) && xml.contains(&second));
        let after = after.model().revisions(after.model().order()[0])?;
        assert_eq!(
            (after.len(), after[0].created_unix_ms),
            (expected.len(), time)
        );
    }
    Ok(())
}

#[test]
fn changes_in_a_cell_and_behind_the_table_are_written_into_their_own_paragraph() -> Result<()> {
    let run = |text: &str| format!(r#"<w:r>{KEPT}<w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let cell = format!(
        r#"<w:p xmlns:w16du="urn:utc">{}{}</w:p><w:p>{}</w:p>"#,
        run("same"),
        insertion(),
        run("U")
    );
    let body = format!(
        r#"<w:p>{}</w:p><w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{cell}</w:tc></w:tr></w:tbl><w:p>{}</w:p><w:p xmlns:w16du="urn:utc">{}{}</w:p>"#,
        run("first"),
        run("U"),
        run("last "),
        deletion()
    );
    let (book, doc) = Package::open(&fixture(Transitional, &body)?.encode()?)?;
    let texts = |model: &Model| -> Result<Vec<String>> {
        let paragraphs = model
            .walk()
            .filter(|&id| matches!(model.object(id), Ok(Object::Paragraph(_))));
        paragraphs
            .map(|id| Ok(model_text(model, id)?.to_owned()))
            .collect()
    };
    let start = doc.snapshot()?;
    let count = start
        .model()
        .walk()
        .map(|id| start.model().revisions(id).map(<[_]>::len));
    assert_eq!(count.sum::<std::result::Result<usize, _>>()?, 2);
    for (decision, expected) in [
        (
            ReviewDecision::Accept,
            ["first", "same新增 new ", "U", "U", "last "],
        ),
        (
            ReviewDecision::Reject,
            ["first", "same", "U", "U", "last brown "],
        ),
    ] {
        let now = doc.snapshot()?;
        let decided = doc.review(now.version(), None, decision)?;
        let (copy, again) = Package::open(&book.encode(&decided)?)?;
        assert_eq!(texts(again.snapshot()?.model())?, expected);
        let xml = part(&copy, MAIN)?;
        assert!(
            !xml.contains("<w:ins ") && !xml.contains("<w:del "),
            "{xml}"
        );
        // No run was written anew, so each keeps what the model does not know.
        let kept = if decision == ReviewDecision::Accept {
            5
        } else {
            6
        };
        assert_eq!(xml.matches("shimmer").count(), kept, "{xml}");
        doc.undo(decided.version())?;
    }
    Ok(())
}
