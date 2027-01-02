//! Inserted and removed paragraph ends. Word 16.0.20625 gave the expected results.
use super::*;
use eoc_model::{EditTarget, review_end};

const KEPT: &str = r#"<w:rPr><w:effect w:val="shimmer"/></w:rPr>"#;

fn by(author: &str) -> String {
    format!(r#"w:id="1" w:author="{author}" w:date="2026-12-31T21:21:00Z""#)
}

fn run(text: &str) -> String {
    format!(r#"<w:r>{KEPT}<w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn deleted(text: &str) -> String {
    let run = run(text).replace("w:t>", "w:delText>");
    let run = run.replace("<w:t ", "<w:delText ");
    format!("<w:del {}>{run}</w:del>", by("First"))
}

fn inserted(text: &str) -> String {
    format!("<w:ins {}>{}</w:ins>", by("First"), run(text))
}

fn paragraph(indent: u32, end: &str, rest: &str, runs: &str) -> String {
    let mark = match end {
        "" => String::new(),
        tag => format!("<w:rPr><w:{tag} {}/></w:rPr>", by("First")),
    };
    format!(r#"<w:p><w:pPr><w:ind w:left="{indent}"/>{mark}{rest}</w:pPr>{runs}</w:p>"#)
}

fn section(width: u32) -> String {
    format!(r#"<w:sectPr><w:pgSz w:w="{width}" w:h="15840"/></w:sectPr>"#)
}

fn open(body: &str) -> Result<(Package, eoc_model::Document)> {
    Package::open(&fixture(Transitional, body)?.encode()?)
}

/// Each paragraph with its indent and the width of the page where a section starts.
fn outline(model: &Model) -> Result<String> {
    let mut out = Vec::new();
    for &id in model.order() {
        let Object::Paragraph(text) = model.object(id)? else {
            out.push("table".to_owned());
            continue;
        };
        let props = model.paragraph_properties(id)?;
        let section = props.section.as_deref();
        let width = section.map(|s| format!("{}:", s.page.width));
        let end = review_end(model.revisions(id)?);
        let marks = [(end.inserted, "+"), (end.removed, "-")]
            .into_iter()
            .filter_map(|(mark, sign)| mark.map(|_| sign));
        out.push(format!(
            "{}{text}{} {}",
            width.unwrap_or_default(),
            marks.collect::<String>(),
            props.flow.start.unwrap_or(0)
        ));
    }
    Ok(out.join(" | "))
}

#[test]
fn a_paragraph_end_that_goes_leaves_the_format_of_the_next_paragraph() -> Result<()> {
    let end = run("DD");
    let last = format!("<w:p>{end}</w:p>");
    for (name, body, before, accepted, rejected) in [
        (
            "both with text",
            [
                paragraph(300, "del", "", &run("AA")),
                paragraph(600, "", "", &run("BB")),
            ]
            .concat(),
            "AA- 300 | BB 600 | DD 0",
            "AABB 600 | DD 0",
            "AA 300 | BB 600 | DD 0",
        ),
        (
            "the first one empty",
            [
                paragraph(300, "del", "", ""),
                paragraph(600, "", "", &run("BB")),
            ]
            .concat(),
            "- 300 | BB 600 | DD 0",
            "BB 600 | DD 0",
            " 300 | BB 600 | DD 0",
        ),
        (
            "the second one removed",
            [
                paragraph(300, "del", "", &run("AA")),
                paragraph(600, "", "", &deleted("BB")),
            ]
            .concat(),
            "AA- 300 |  600 | DD 0",
            "AA 600 | DD 0",
            "AA 300 | BB 600 | DD 0",
        ),
        (
            "three in a row",
            [
                paragraph(300, "del", "", &run("AA")),
                paragraph(600, "del", "", &deleted("BB")),
                paragraph(900, "", "", &run("CC")),
            ]
            .concat(),
            "AA- 300 | - 600 | CC 900 | DD 0",
            "AACC 900 | DD 0",
            "AA 300 | BB 600 | CC 900 | DD 0",
        ),
        (
            "an inserted end",
            [
                paragraph(300, "ins", "", &run("AA")),
                paragraph(600, "", "", &run("BB")),
            ]
            .concat(),
            "AA+ 300 | BB 600 | DD 0",
            "AA 300 | BB 600 | DD 0",
            "AABB 600 | DD 0",
        ),
        (
            "an inserted paragraph",
            [
                paragraph(300, "ins", "", &inserted("AA")),
                paragraph(600, "", "", &run("BB")),
            ]
            .concat(),
            "AA+ 300 | BB 600 | DD 0",
            "AA 300 | BB 600 | DD 0",
            "BB 600 | DD 0",
        ),
    ] {
        let (book, doc) = open(&[body, last.clone()].concat())?;
        let start = doc.snapshot()?;
        assert_eq!(outline(start.model())?, before, "{name}");
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            let now = doc.snapshot()?;
            let decided = doc.review(now.version(), None, decision)?;
            assert_eq!(outline(decided.model())?, expected, "{name} {decision:?}");
            let saved = book.encode(&decided);
            let saved = saved.unwrap_or_else(|error| panic!("{name} {decision:?}: {error:?}"));
            let (copy, again) = Package::open(&saved)?;
            assert_eq!(outline(again.snapshot()?.model())?, expected, "{name}");
            let xml = part(&copy, MAIN)?;
            assert!(!xml.contains("<w:ins") && !xml.contains("<w:del"), "{xml}");
            // Each run keeps what the model does not know.
            let runs = xml.matches("<w:r>").count();
            assert_eq!(xml.matches("shimmer").count(), runs, "{xml}");
            let undone = doc.undo(decided.version())?;
            assert_eq!(outline(undone.model())?, before, "{name}");
        }
    }
    Ok(())
}

#[test]
fn a_section_break_goes_with_the_paragraph_end_that_carries_it() -> Result<()> {
    let p = |text: &str, end: &str, width: u32| {
        let rest = if width > 0 {
            section(width)
        } else {
            String::new()
        };
        paragraph(0, end, &rest, &run(text))
    };
    for (body, accepted, rejected) in [
        (
            [
                p("A0", "", 0),
                p("AA", "del", 8000),
                p("BB", "", 0),
                p("CC", "", 9000),
            ]
            .concat(),
            "9000:A0 0 | AABB 0 | CC 0 | 10000:DD 0",
            "8000:A0 0 | AA 0 | 9000:BB 0 | CC 0 | 10000:DD 0",
        ),
        (
            [
                p("A0", "", 8000),
                p("AA", "del", 0),
                p("BB", "", 0),
                p("CC", "", 9000),
            ]
            .concat(),
            "8000:A0 0 | 9000:AABB 0 | CC 0 | 10000:DD 0",
            "8000:A0 0 | 9000:AA 0 | BB 0 | CC 0 | 10000:DD 0",
        ),
        (
            [
                p("A0", "", 0),
                p("AA", "del", 0),
                p("BB", "", 8000),
                p("CC", "", 9000),
            ]
            .concat(),
            "8000:A0 0 | AABB 0 | 9000:CC 0 | 10000:DD 0",
            "8000:A0 0 | AA 0 | BB 0 | 9000:CC 0 | 10000:DD 0",
        ),
        (
            [p("A0", "", 0), p("AA", "del", 8000), p("BB", "", 9000)].concat(),
            "9000:A0 0 | AABB 0 | 10000:DD 0",
            "8000:A0 0 | AA 0 | 9000:BB 0 | 10000:DD 0",
        ),
        (
            [
                p("A0", "", 0),
                p("", "del", 8000),
                p("BB", "", 0),
                p("CC", "", 9000),
            ]
            .concat(),
            "9000:A0 0 | BB 0 | CC 0 | 10000:DD 0",
            "8000:A0 0 |  0 | 9000:BB 0 | CC 0 | 10000:DD 0",
        ),
        (
            [
                p("A0", "", 0),
                p("AA", "ins", 8000),
                p("BB", "", 0),
                p("CC", "", 9000),
            ]
            .concat(),
            "8000:A0 0 | AA 0 | 9000:BB 0 | CC 0 | 10000:DD 0",
            "9000:A0 0 | AABB 0 | CC 0 | 10000:DD 0",
        ),
    ] {
        let last = format!("<w:p>{}</w:p>{}", run("DD"), section(10000));
        let (book, doc) = open(&[body, last].concat())?;
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            let start = doc.snapshot()?;
            let decided = doc.review(start.version(), None, decision)?;
            assert_eq!(outline(decided.model())?, expected, "{decision:?}");
            let (_, again) = Package::open(&book.encode(&decided)?)?;
            assert_eq!(outline(again.snapshot()?.model())?, expected);
            doc.undo(decided.version())?;
        }
    }
    Ok(())
}

#[test]
fn one_entry_reaches_over_paragraphs_until_another_author_or_plain_text_follows() -> Result<()> {
    let second = deleted("CC").replace("First", "Second");
    let body = [
        paragraph(0, "del", "", &[run("A"), deleted("A")].concat()),
        paragraph(0, "del", "", &deleted("BB")),
        paragraph(0, "", "", &[second, run("D"), deleted("D")].concat()),
    ]
    .concat();
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let ids: Vec<Vec<_>> = model
        .order()
        .iter()
        .map(|&id| Ok(model.revisions(id)?.iter().map(|r| r.id).collect()))
        .collect::<Result<_>>()?;
    assert_eq!(ids[0], ids[1]);
    assert_eq!((ids[0].len(), ids[2].len()), (1, 2));
    assert!(!ids[2].contains(&ids[0][0]));
    // One decision counts for every paragraph of the entry and leaves the others open.
    let decided = doc.review(start.version(), Some(ids[0][0]), ReviewDecision::Accept)?;
    assert_eq!(outline(decided.model())?, "AD 0");
    let id = decided.model().order()[0];
    let left: Vec<_> = decided
        .model()
        .revisions(id)?
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(left, ids[2]);
    let (copy, again) = Package::open(&book.encode(&decided)?)?;
    assert_eq!(outline(again.snapshot()?.model())?, "AD 0");
    assert_eq!(part(&copy, MAIN)?.matches("<w:del ").count(), 2);
    Ok(())
}

#[test]
fn typing_beside_a_changed_end_keeps_it_and_untouched_markup() -> Result<()> {
    let body = [
        paragraph(300, "del", "", &[run("AA"), deleted("aa")].concat()),
        paragraph(600, "", "", &[deleted("bb"), run("BB")].concat()),
    ]
    .concat();
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let (first, next) = (start.model().order()[0], start.model().order()[1]);
    let typed = doc.edit(start.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(first), &[(0..0, "x")])?;
        tx.replace_utf8(EditTarget::Object(next), &[(2..2, "y")])
    })?;
    let (copy, again) = Package::open(&book.encode(&typed)?)?;
    assert_eq!(outline(again.snapshot()?.model())?, "xAA- 300 | BBy 600");
    let mark = format!("<w:rPr><w:del {}/></w:rPr>", by("First"));
    assert!(part(&copy, MAIN)?.contains(&mark));
    // A paragraph that was edited before the decision keeps both the edit and its markup.
    let decided = doc.review(typed.version(), None, ReviewDecision::Accept)?;
    let edited = doc.edit(decided.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(first), &[(3..3, "-")])
    })?;
    let (copy, again) = Package::open(&book.encode(&edited)?)?;
    assert_eq!(outline(again.snapshot()?.model())?, "xAA-BBy 600");
    assert_eq!(part(&copy, MAIN)?.matches("shimmer").count(), 2);
    Ok(())
}

#[test]
fn an_end_without_a_place_for_its_text_keeps_the_paragraph_locked() -> Result<()> {
    let table = "<w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>";
    let last = format!("<w:p>{}</w:p>", run("DD"));
    for (body, open_paragraph) in [
        // Word puts this text into the first cell.
        (
            [&paragraph(0, "del", "", &run("AA")), table, &last].concat(),
            false,
        ),
        // Nothing follows, and the text has to stay somewhere.
        (
            [last.as_str(), &paragraph(0, "del", "", &run("AA"))].concat(),
            false,
        ),
        (
            [last.as_str(), &paragraph(0, "del", "", &deleted("AA"))].concat(),
            true,
        ),
    ] {
        let (book, doc) = open(&body)?;
        let start = doc.snapshot()?;
        let model = start.model();
        let locked = model
            .order()
            .iter()
            .any(|&id| model.capability(id) != Ok(Capability::Editable));
        assert_eq!(!locked, open_paragraph, "{body}");
        if open_paragraph {
            let decided = doc.review(start.version(), None, ReviewDecision::Accept)?;
            let (_, again) = Package::open(&book.encode(&decided)?)?;
            assert_eq!(outline(again.snapshot()?.model())?, "DD 0");
        }
    }
    Ok(())
}

#[test]
fn enter_and_removed_ends_are_saved_over_open_changes() -> Result<()> {
    let prior = format!(
        r#"<w:pPrChange {}><w:pPr><w:ind w:left="900"/></w:pPr></w:pPrChange>"#,
        by("First")
    );
    let last = format!("<w:p>{}</w:p>", run("EE"));
    let sources = [
        ("plain", paragraph(300, "", "", &run("AABB"))),
        ("format", paragraph(300, "", &prior, &run("AABB"))),
        ("inserted", paragraph(300, "", "", &inserted("AABB"))),
        (
            "removed",
            paragraph(300, "", "", &[run("AA"), deleted("xx"), run("BB")].concat()),
        ),
        ("end inserted", paragraph(300, "ins", "", &run("AABB"))),
        ("end removed", paragraph(300, "del", "", &run("AABB"))),
        ("section", paragraph(300, "", &section(8000), &run("AABB"))),
    ];
    for (name, first) in sources {
        let second = r#"<w:p><w:pPr><w:ind w:left="600"/><w:divId w:val="7"/></w:pPr>"#;
        let body = [
            &first,
            second,
            &run("CCDD"),
            "</w:p>",
            &last,
            &section(9000),
        ]
        .concat();
        for edit in 0..9 {
            let (book, doc) = open(&body)?;
            let start = doc.snapshot()?;
            let (id, next) = (start.model().order()[0], start.model().order()[1]);
            let edited = doc.edit(start.version(), |tx| {
                let (to, text) = match edit {
                    0..3 => {
                        return tx.track_split(id, edit * 2, AUTHOR, Some(TIME)).map(drop);
                    }
                    6.. => return tx.split_paragraph(id, (edit - 6) * 2).map(drop),
                    3 => ((next, 0), ""),
                    4 => ((next, 2), ""),
                    _ => ((next, 2), "z"),
                };
                let (id, at) =
                    tx.track_removal((id, if edit == 3 { 4 } else { 2 }), to, AUTHOR, Some(TIME))?;
                if !text.is_empty() {
                    tx.track_text(id, at..at, text, AUTHOR, Some(TIME))?;
                }
                Ok(())
            })?;
            let expected = outline(edited.model())?;
            let saved = book.encode(&edited);
            let saved = saved.unwrap_or_else(|error| panic!("{name} {edit}: {error:?}"));
            let (copy, again) = Package::open(&saved)?;
            let found = again.snapshot()?;
            assert_eq!(outline(found.model())?, expected, "{name} {edit}");
            let xml = part(&copy, MAIN)?;
            if (3..6).contains(&edit) {
                // The earlier properties keep what the model does not know.
                let earlier = xml.rsplit_once("<w:pPrChange ").map(|(_, rest)| rest);
                assert!(earlier.is_some_and(|xml| xml.contains("divId")), "{xml}");
            }
            if !xml.contains("w:author=") {
                // Nothing is open any more, so there is nothing to decide.
                continue;
            }
            for decision in [ReviewDecision::Accept, ReviewDecision::Reject] {
                let now = doc.snapshot()?;
                let ours = doc.review(now.version(), None, decision)?;
                let now = again.snapshot()?;
                let theirs = again.review(now.version(), None, decision)?;
                let expected = outline(ours.model())?;
                assert_eq!(
                    outline(theirs.model())?,
                    expected,
                    "{name} {edit} {decision:?}"
                );
                for (book, decided) in [(&book, &ours), (&copy, &theirs)] {
                    let saved = book.encode(decided);
                    let saved = saved
                        .unwrap_or_else(|error| panic!("{name} {edit} {decision:?}: {error:?}"));
                    let (plain, last) = Package::open(&saved)?;
                    assert_eq!(outline(last.snapshot()?.model())?, expected);
                    // The text of the file is still in the runs of the file.
                    let xml = part(&plain, MAIN)?;
                    let bare = |run: &str| run.contains("<w:t") && !run.contains("shimmer");
                    let bare: Vec<_> = xml.split("<w:r>").filter(|run| bare(run)).collect();
                    let from_file = ["AA", "BB", "CC", "DD", "EE"];
                    let lost = bare
                        .iter()
                        .filter(|run| from_file.iter().any(|t| run.contains(t)));
                    let whole = edit < 6 && decision == ReviewDecision::Reject;
                    if whole && std::ptr::eq(decided, &ours) {
                        assert_eq!(lost.count(), 0, "{name} {edit}: {xml}");
                    }
                }
                doc.undo(ours.version())?;
                again.undo(theirs.version())?;
            }
        }
    }
    Ok(())
}

#[test]
fn the_front_end_is_saved_with_the_format_of_the_text_before_it() -> Result<()> {
    let bold = r#"<w:r><w:rPr><w:b/></w:rPr><w:t>AABB</w:t></w:r>"#;
    let hint = r#"<w:rFonts w:hint="eastAsia"/>"#;
    let first = paragraph(300, "del", "", bold);
    let first = first.replacen(
        "/></w:rPr></w:pPr>",
        &format!("/>{hint}</w:rPr></w:pPr>"),
        1,
    );
    let (book, doc) = open(&[first, paragraph(600, "", "", &run("CCDD"))].concat())?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let split = doc.track_split(start.version(), id, 2, AUTHOR, Some(TIME))?;
    let (copy, again) = Package::open(&book.encode(&split)?)?;
    let found = again.snapshot()?;
    let model = found.model();
    let mark = |index: usize| -> Result<Option<bool>> {
        let props = model.paragraph_properties(model.order()[index])?;
        Ok(props.mark.bold)
    };
    assert_eq!((mark(0)?, mark(1)?), (Some(true), None));
    assert_eq!(outline(model)?, "AA+ 300 | BB- 300 | CCDD 600");
    // What the model does not know stays at the mark.
    let xml = part(&copy, MAIN)?;
    let front = xml.split("</w:pPr>").next().unwrap_or_default();
    assert!(front.contains(hint) && front.contains("<w:ins "), "{front}");
    Ok(())
}

/// The body with a table whose only cell holds these paragraphs.
fn celled(paragraphs: &str) -> String {
    format!(
        r#"<w:p>{}</w:p><w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{paragraphs}</w:tc></w:tr></w:tbl><w:p>{}</w:p>"#,
        run("A0"),
        run("EE")
    )
}

/// The paragraphs of all cells like `outline`, without sections.
fn cells(model: &Model) -> Result<String> {
    let mut out = Vec::new();
    for id in model.walk().filter(|&id| model.cell_of(id).is_some()) {
        let end = review_end(model.revisions(id)?);
        let marks = [(end.inserted, "+"), (end.removed, "-")].into_iter();
        let marks: String = marks
            .filter_map(|(mark, sign)| mark.map(|_| sign))
            .collect();
        let start = model.paragraph_properties(id)?.flow.start.unwrap_or(0);
        out.push(format!("{}{marks} {start}", model_text(model, id)?));
    }
    Ok(out.join(" | "))
}

#[test]
fn paragraph_ends_in_a_cell_are_decided_and_edited_like_those_of_the_body() -> Result<()> {
    let both = [
        paragraph(300, "del", "", &run("AA")),
        paragraph(600, "", "", &run("BB")),
    ]
    .concat();
    let (book, doc) = open(&celled(&both))?;
    for (decision, expected) in [
        (ReviewDecision::Accept, "AABB 600"),
        (ReviewDecision::Reject, "AA 300 | BB 600"),
    ] {
        let start = doc.snapshot()?;
        assert_eq!(cells(start.model())?, "AA- 300 | BB 600");
        let decided = doc.review(start.version(), None, decision)?;
        assert_eq!(cells(decided.model())?, expected);
        let saved = book.encode(&decided);
        let saved = saved.unwrap_or_else(|error| panic!("{decision:?}: {error:?}"));
        let (copy, again) = Package::open(&saved)?;
        assert_eq!(cells(again.snapshot()?.model())?, expected);
        let xml = part(&copy, MAIN)?;
        assert_eq!(xml.matches("shimmer").count(), xml.matches("<w:r>").count());
        doc.undo(decided.version())?;
    }
    let plain = [
        paragraph(300, "", "", &run("AABB")),
        paragraph(600, "", "", &run("CCDD")),
    ]
    .concat();
    let (book, doc) = open(&celled(&plain))?;
    let start = doc.snapshot()?;
    let table = start.model().order()[1];
    let cell = eoc_model::CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let story = start.model().story(cell)?.to_vec();
    for (edit, now, accepted) in [
        (
            0,
            "+ 300 | AABB 300 | CCDD 600",
            " 300 | AABB 300 | CCDD 600",
        ),
        (
            1,
            "AA+ 300 | BB 300 | CCDD 600",
            "AA 300 | BB 300 | CCDD 600",
        ),
        (
            2,
            "AABB+ 300 |  300 | CCDD 600",
            "AABB 300 |  300 | CCDD 600",
        ),
        (3, "AA- 300 | DD 300", "AADD 300"),
    ] {
        let start = doc.snapshot()?;
        let edited = doc.edit(start.version(), |tx| {
            if edit < 3 {
                return tx
                    .track_split(story[0], edit * 2, AUTHOR, Some(TIME))
                    .map(drop);
            }
            tx.track_removal((story[0], 2), (story[1], 2), AUTHOR, Some(TIME))
                .map(drop)
        })?;
        assert_eq!(cells(edited.model())?, now);
        let saved = book.encode(&edited);
        let saved = saved.unwrap_or_else(|error| panic!("{now}: {error:?}"));
        let (copy, again) = Package::open(&saved)?;
        let found = again.snapshot()?;
        assert_eq!(cells(found.model())?, now);
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, "AABB 300 | CCDD 600"),
        ] {
            let now = again.snapshot()?;
            let decided = again.review(now.version(), None, decision)?;
            assert_eq!(
                cells(decided.model())?,
                expected,
                "{now:?}",
                now = now.version()
            );
            let (_, last) = Package::open(&copy.encode(&decided)?)?;
            assert_eq!(cells(last.snapshot()?.model())?, expected);
            again.undo(decided.version())?;
        }
        doc.undo(edited.version())?;
    }
    Ok(())
}

#[test]
fn changes_behind_a_table_are_written_into_their_own_paragraph() -> Result<()> {
    let inner = [
        paragraph(0, "", "", &[run("T"), inserted("in")].concat()),
        paragraph(0, "", "", &run("U")),
    ]
    .concat();
    let body = [
        celled(&inner),
        paragraph(0, "", "", &[run("F"), deleted("gone")].concat()),
    ]
    .concat();
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let decided = doc.review(start.version(), None, ReviewDecision::Accept)?;
    let (copy, again) = Package::open(&book.encode(&decided)?)?;
    let found = again.snapshot()?;
    assert_eq!(outline(found.model())?, "A0 0 | table | EE 0 | F 0");
    assert_eq!(cells(found.model())?, "Tin 0 | U 0");
    let xml = part(&copy, MAIN)?;
    assert!(!xml.contains("<w:ins") && !xml.contains("<w:del"), "{xml}");
    assert_eq!(xml.matches("shimmer").count(), xml.matches("<w:r>").count());
    Ok(())
}
