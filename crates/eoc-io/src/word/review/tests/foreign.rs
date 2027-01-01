//! Tracked changes as Word writes them, with attributes and properties that the model does not know.
use super::*;
use eoc_model::{Document, EditTarget, Snapshot};

const DATE: &str =
    r#"w:author="Author" w:date="2026-12-31T21:21:00Z" w16du:dateUtc="2027-01-01T02:21:00Z""#;
const LINE: &str = r#"<w:rPr><w:u w:val="single"/></w:rPr>"#;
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
    format!(r#"<w:r w:rsidDel="00A4">{LINE}<w:{tag} xml:space="preserve">brown </w:{tag}></w:r>"#)
}

fn deletion() -> String {
    format!(r#"<w:del w:id="1" {DATE}>{}</w:del>"#, removed("delText"))
}

fn bold(id: u8) -> String {
    format!(r#"<w:rPr><w:b/><w:rPrChange w:id="{id}" {DATE}>{LINE}</w:rPrChange></w:rPr>"#)
}

fn body() -> String {
    format!(
        r#"<w:p xmlns:w16du="urn:utc" w:rsidR="00A1"><w:pPr>{HINT}</w:pPr>{}<w:proofErr w:type="spellStart"/><w:r w:rsidRPr="00A3">{LINE}<w:lastRenderedPageBreak/><w:t xml:space="preserve">The quick </w:t></w:r>{}<w:r>{}<w:lastRenderedPageBreak/><w:t>fox</w:t></w:r><w:r>{}<w:t xml:space="preserve"> jumps</w:t></w:r></w:p>"#,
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
            _ => source.replace(&bold(2), LINE).replace(&bold(3), LINE),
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
            .replace(&bold(2), LINE)
            .replace(&bold(3), LINE)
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
                r#"<w:r w:rsidRPr="00A3">{LINE}<w:{tag} xml:space="preserve">{text}</w:{tag}></w:r>"#
            );
            assert_eq!(xml.matches(&run).count(), count, "{text} {xml}");
        }
        assert!(xml.contains(&format!("<w:rPr>{}</w:rPr></w:rPrChange>", inner_line())));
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

fn inner_line() -> &'static str {
    LINE.trim_start_matches("<w:rPr>")
        .trim_end_matches("</w:rPr>")
}

#[test]
fn a_change_inside_a_link_is_decided_without_touching_the_link() -> Result<()> {
    for class in [Strict, Transitional] {
        let head = r#"<w:hyperlink w:anchor="Q" w:history="1"><w:r><w:t>A</w:t></w:r>"#;
        let run = r#"<w:r w:rsidR="00A2"><w:rPr><w:u w:val="single"/></w:rPr><w:t>B</w:t></w:r>"#;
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
