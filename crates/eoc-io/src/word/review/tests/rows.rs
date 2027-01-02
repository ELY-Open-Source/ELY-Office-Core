//! Changed rows and changed ends of cells and documents. Word 16.0.20625 gave the expected results.
use super::ends::{by, deleted, inserted, open, paragraph, run};
use super::*;

fn row(mark: &str, cells: &[String]) -> String {
    let mark = match mark {
        "" => String::new(),
        tag => format!("<w:trPr><w:{tag} {}/></w:trPr>", by("First")),
    };
    let cell = |body: &String| {
        format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{body}</w:tc>"#)
    };
    let cells: String = cells.iter().map(cell).collect();
    format!("<w:tr>{mark}{cells}</w:tr>")
}

fn table(rows: &[String]) -> String {
    let rows = rows.concat();
    let plain = paragraph(0, "", "", &run("00"));
    let last = [
        paragraph(300, "", "", &run("CC")),
        paragraph(0, "", "", &run("EE")),
    ]
    .concat();
    format!(
        r#"{plain}<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>{last}"#
    )
}

/// Every paragraph in reading order with the marks of its end and its indent.
fn shown(model: &Model) -> Result<String> {
    let mut out = Vec::new();
    for id in model.walk() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let end = review_end(model.revisions(id)?);
        let sign = |mark: Option<ReviewMark>, sign| mark.map_or("", |_| sign);
        let (added, gone) = (sign(end.inserted, "+"), sign(end.removed, "-"));
        let start = model.paragraph_properties(id)?.flow.start.unwrap_or(0);
        out.push(format!("{}{added}{gone} {start}", model_text(model, id)?));
    }
    Ok(out.join(" | "))
}

fn entries(model: &Model) -> Result<usize> {
    let mut ids = BTreeSet::new();
    for id in model.walk() {
        ids.extend(model.revisions(id)?.iter().map(|revision| revision.id));
    }
    Ok(ids.len())
}

fn editable(model: &Model) -> bool {
    let mut all = model.walk();
    all.all(|id| model.capability(id) == Ok(Capability::Editable))
}

const OTHERS: &str = "00 0 | 11 50 | 12 50 | 31 50 | 32 50 | CC 300 | EE 0";

#[test]
fn changed_rows_and_last_ends_are_decided_and_saved_as_in_word() -> Result<()> {
    let plain = |text: &str| paragraph(50, "", "", &run(text));
    let gone = |text: &str| paragraph(50, "del", "", &deleted(text));
    let new = |text: &str| paragraph(50, "ins", "", &inserted(text));
    let around = |middle: String| {
        table(&[
            row("", &[plain("11"), plain("12")]),
            middle,
            row("", &[plain("31"), plain("32")]),
        ])
    };
    let restored = "00 0 | 11 50 | 12 50 | 21 50 | 22 50 | 31 50 | 32 50 | CC 300 | EE 0";
    let first = paragraph(0, "", "", &run("00"));
    for (name, body, accepted, rejected) in [
        (
            "row deleted",
            around(row("del", &[gone("21"), gone("22")])),
            OTHERS,
            restored,
        ),
        (
            "only the cells of the row are marked",
            around(row("", &[gone("21"), gone("22")])),
            OTHERS,
            restored,
        ),
        (
            "row inserted",
            around(row("ins", &[new("21"), new("22")])),
            restored,
            OTHERS,
        ),
        (
            "table deleted",
            table(&[
                row("del", &[gone("11"), gone("12")]),
                row("del", &[gone("21"), gone("22")]),
            ]),
            "00 0 | CC 300 | EE 0",
            "00 0 | 11 50 | 12 50 | 21 50 | 22 50 | CC 300 | EE 0",
        ),
        (
            "last end removed",
            [first.as_str(), &paragraph(100, "del", "", &run("AA"))].concat(),
            "00 0 | AA 0",
            "00 0 | AA 100",
        ),
        (
            "last two removed",
            [
                first.as_str(),
                &paragraph(100, "del", "", &run("AA")),
                &paragraph(200, "del", "", &deleted("BB")),
            ]
            .concat(),
            "00 0 | AA 0",
            "00 0 | AA 100 | BB 200",
        ),
        (
            "last end inserted",
            [first.as_str(), &paragraph(100, "ins", "", &run("AA"))].concat(),
            "00 0 | AA 100",
            "00 0 | AA 0",
        ),
    ] {
        let (book, doc) = open(&body)?;
        let start = doc.snapshot()?;
        assert_eq!(entries(start.model())?, 1, "{name}");
        assert!(editable(start.model()), "{name}");
        let before = shown(start.model())?;
        for (decision, expected) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            let now = doc.snapshot()?;
            let decided = doc.review(now.version(), None, decision)?;
            assert_eq!(shown(decided.model())?, expected, "{name} {decision:?}");
            let saved = book.encode(&decided);
            let saved = saved.unwrap_or_else(|error| panic!("{name} {decision:?}: {error:?}"));
            let (copy, again) = Package::open(&saved)?;
            let found = again.snapshot()?;
            assert_eq!(shown(found.model())?, expected, "{name} {decision:?}");
            let xml = part(&copy, MAIN)?;
            assert!(!xml.contains("w:author="), "{name} {decision:?}: {xml}");
            assert_eq!(xml.matches("shimmer").count(), xml.matches("<w:r>").count());
            let undone = doc.undo(decided.version())?;
            assert_eq!(shown(undone.model())?, before);
        }
    }
    Ok(())
}

#[test]
fn an_end_that_would_take_its_text_out_of_the_cell_stays_open() -> Result<()> {
    let text = |end: &str, text: &str| paragraph(200, end, "", &run(text));
    // A table cannot take the text that runs on, so the removed end cannot go. The inserted one means
    // nothing, because the other cell of its row has none.
    let inner = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="900"/></w:tblGrid>{}</w:tbl>"#,
        row("", &[text("", "N")])
    );
    let nested = |last: &str| [inner.as_str(), &text("", last)].concat();
    let body = table(&[
        row(
            "",
            &[[text("", "AA"), text("del", "BB")].concat(), nested("12")],
        ),
        row("", &[text("ins", "21"), nested("22")]),
    ]);
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    assert!(editable(start.model()));
    let shows = |model: &Model, ends: [&str; 2]| -> Result<()> {
        let [first, next] = ends;
        let expected = format!(
            "00 0 | AA 200 | BB{first} 200 | N 200 | 12 200 | 21{next} 200 | N 200 | 22 200 | CC 300 | EE 0"
        );
        assert_eq!(shown(model)?, expected);
        Ok(())
    };
    shows(start.model(), ["-", "+"])?;
    let only = |mark: fn(ReviewEnd) -> Option<ReviewMark>| -> Result<RevisionId> {
        for id in start.model().walk() {
            if let Some(mark) = mark(review_end(start.model().revisions(id)?)) {
                return Ok(mark.id);
            }
        }
        panic!("the change is missing")
    };
    let removed = only(|end| end.removed)?;
    let refused = doc.review(start.version(), Some(removed), ReviewDecision::Accept);
    assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
    for (decision, left) in [
        (ReviewDecision::Accept, ["-", ""]),
        (ReviewDecision::Reject, ["", ""]),
    ] {
        let now = doc.snapshot()?;
        let decided = doc.review(now.version(), None, decision)?;
        shows(decided.model(), left)?;
        let (_, again) = Package::open(&book.encode(&decided)?)?;
        shows(again.snapshot()?.model(), left)?;
        doc.undo(decided.version())?;
    }
    // The text can be edited, and the mark of the end stays.
    let now = doc.snapshot()?;
    let cell = now.model().walk().nth(3).ok_or(Error::InvalidPackage)?;
    let typed = doc.edit(now.version(), |tx| {
        tx.replace_utf8(eoc_model::EditTarget::Object(cell), &[(1..1, "x")])
    })?;
    let (_, again) = Package::open(&book.encode(&typed)?)?;
    let found = shown(again.snapshot()?.model())?;
    assert!(found.contains("BxB- 200"), "{found}");
    Ok(())
}

#[test]
fn a_row_that_is_marked_without_its_cells_is_reported_and_kept() -> Result<()> {
    let plain = |text: &str| paragraph(50, "", "", &run(text));
    let body = table(&[
        row("del", &[plain("11"), plain("12")]),
        row("", &[plain("21"), plain("22")]),
    ]);
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let named = |model: &Model| {
        let mut all = model.diagnostics();
        all.any(|d| d.kind == eoc_model::DiagnosticKind::UnknownLayoutOption)
    };
    assert!(named(start.model()));
    let first = start.model().order()[0];
    // The mark of the row decides alone in Word, so the marks of its cells must not.
    let end = |end: &str, inner: &str| paragraph(50, end, "", inner);
    for (mark, cells, decision) in [
        (
            "del",
            [end("del", &deleted("11")), end("", &deleted("12"))],
            ReviewDecision::Accept,
        ),
        (
            "ins",
            [end("ins", &run("11")), end("ins", &run("12"))],
            ReviewDecision::Reject,
        ),
        (
            "del",
            [end("del", &run("11")), end("del", &run("12"))],
            ReviewDecision::Accept,
        ),
    ] {
        let rows = [row(mark, &cells), row("", &[plain("21"), plain("22")])];
        let (_, other) = open(&table(&rows))?;
        let now = other.snapshot()?;
        assert!(named(now.model()));
        let decided = other.review(now.version(), None, decision)?;
        let model = decided.model();
        let mut tables = model.walk().filter_map(|id| match model.object(id) {
            Ok(Object::Table(table)) => Some((table.rows(), table.row_cells(0).len())),
            _ => None,
        });
        assert_eq!(tables.next(), Some((2, 2)), "{mark}");
        assert!(shown(model)?.contains("21 50 | 22 50 | CC"), "{mark}");
    }
    let typed = doc.edit(start.version(), |tx| {
        tx.replace_utf8(eoc_model::EditTarget::Object(first), &[(0..0, "x")])
    })?;
    let (copy, again) = Package::open(&book.encode(&typed)?)?;
    assert!(part(&copy, MAIN)?.contains("<w:trPr><w:del "));
    assert!(named(again.snapshot()?.model()));
    Ok(())
}

#[test]
fn a_row_goes_with_its_comments_but_not_with_half_of_a_bookmark() -> Result<()> {
    let plain = |text: &str| paragraph(50, "", "", &run(text));
    let gone = |inner: &str| paragraph(50, "del", "", inner);
    let comment = |id: u32, text: &str| {
        format!(
            r#"<w:commentRangeStart w:id="{id}"/>{text}<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#
        )
    };
    let first = paragraph(50, "", "", &comment(8, &run("11")));
    let marked = |inner: &str| {
        let new = |inner: &str| paragraph(50, "ins", "", inner);
        let cells = [new(inner), new(&inserted("22"))];
        let left = row("", &[first.clone(), plain("12")]);
        [
            table(&[left, row("ins", &cells)]),
            table(&[row("ins", &cells)]),
        ]
    };
    let said = |id: u32, text: &str| {
        format!(
            r#"<w:comment w:id="{id}" w:author="EOC" w:date="2024-01-01T00:00:00Z"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
        )
    };
    for (body, kept) in marked(&comment(7, &inserted("21")))
        .into_iter()
        .zip([true, false])
    {
        let mut parts = fixture(Transitional, &body)?;
        let base = parts.clone();
        let w = Transitional.word();
        let more = if kept { said(8, "KEPT") } else { String::new() };
        let text = format!(
            r#"<w:comments xmlns:w="{w}">{}{more}</w:comments>"#,
            said(7, "GONE")
        );
        crate::opc::attach_word_xml(&Opc::open(&base)?, &mut parts, "comments", text)?;
        let (book, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let decided = doc.review(start.version(), None, ReviewDecision::Reject)?;
        let expected = match kept {
            true => "00 0 | 11 50 | 12 50 | CC 300 | EE 0",
            false => "00 0 | CC 300 | EE 0",
        };
        assert_eq!(shown(decided.model())?, expected);
        let (copy, again) = Package::open(&book.encode(&decided)?)?;
        let found = again.snapshot()?;
        assert_eq!(shown(found.model())?, expected);
        assert_eq!(found.model().comments().count(), usize::from(kept));
        let xml = part(&copy, "word/comments1.xml")?;
        assert!(
            xml.contains("KEPT") == kept && !xml.contains("GONE"),
            "{xml}"
        );
        let undone = doc.undo(decided.version())?;
        assert_eq!(book.encode(&undone)?, book.encode(&start)?);
    }
    let half = r#"<w:bookmarkStart w:id="5" w:name="A"/>"#;
    let end = r#"<w:bookmarkEnd w:id="5"/>"#;
    let body = table(&[
        row("", &[plain("11"), plain("12")]),
        row(
            "del",
            &[gone(&[half, &deleted("21")].concat()), gone(&deleted("22"))],
        ),
    ]);
    let body = body.replacen("</w:tbl>", &format!("</w:tbl>{end}"), 1);
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let decided = doc.review(start.version(), None, ReviewDecision::Accept)?;
    assert_eq!(
        shown(decided.model())?,
        "00 0 | 11 50 | 12 50 | CC 300 | EE 0"
    );
    assert_eq!(book.encode(&decided), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn a_row_with_locked_text_or_changes_that_are_not_read_stays_whole() -> Result<()> {
    let gone = |inner: &str| paragraph(50, "del", "", inner);
    let other = gone(&deleted("22"));
    let locked = format!(
        r#"<w:sdt><w:sdtPr><w:id w:val="9"/><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>"#,
        gone(&deleted("20"))
    );
    let cell = [locked, gone(&deleted("21"))].concat();
    let (_, doc) = open(&table(&[row("del", &[cell, other.clone()])]))?;
    let start = doc.snapshot()?;
    let refused = doc.review(start.version(), None, ReviewDecision::Accept);
    let level = Capability::ReadOnly;
    assert!(matches!(refused, Err(ModelError::Restricted { level: found, .. }) if found == level));
    // A removed note is not read yet. Word takes the whole row away, so no cell may go alone.
    let note = format!(
        r#"<w:del {}><w:r><w:footnoteReference w:id="2"/></w:r></w:del>"#,
        by("First")
    );
    let noted = gone(&[deleted("21"), note].concat());
    let (_, doc) = open(&table(&[row("del", &[noted, other])]))?;
    let start = doc.snapshot()?;
    let ends = |model: &Model| -> Result<Vec<ReviewEnd>> {
        let cells = model.walk().filter(|&id| model.cell_of(id).is_some());
        cells
            .map(|id| Ok(review_end(model.revisions(id)?)))
            .collect()
    };
    let before = ends(start.model())?;
    assert_eq!(before.len(), 2);
    let decided = doc.review(start.version(), None, ReviewDecision::Accept)?;
    assert_eq!(ends(decided.model())?, before);
    Ok(())
}

#[test]
fn a_shorter_row_is_written_with_the_columns_it_leaves_free_as_in_word() -> Result<()> {
    let p = |text: &str| paragraph(50, "", "", &run(text));
    let out = paragraph(50, "del", "", &run("11"));
    let wide = |xml: String| {
        let (head, tail) = xml.split_at(xml.rfind("<w:tcW").unwrap_or(0));
        [head, &tail.replacen("2000", "3000", 1)].concat()
    };
    let rows = [
        wide(row("", &[out, p("12")])),
        wide(row("", &[p("21"), p("22")])),
    ];
    let body = table(&rows).replacen(
        r#"<w:gridCol w:w="2000"/></w:tblGrid>"#,
        r#"<w:gridCol w:w="3000"/></w:tblGrid>"#,
        1,
    );
    let (book, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let decided = doc.review(start.version(), None, ReviewDecision::Accept)?;
    let (copy, _) = Package::open(&book.encode(&decided)?)?;
    let xml = part(&copy, MAIN)?;
    let tree = xml::parse(xml)?;
    let values = |name: &str, key: &str| -> Vec<String> {
        let w = Transitional.word();
        let nodes = tree.descendants().filter(|n| n.has_tag_name((w, name)));
        nodes
            .filter_map(|n| n.attribute((w, key)).map(str::to_owned))
            .collect()
    };
    assert_eq!(values("gridCol", "w"), ["2000", "1000", "2000"]);
    assert_eq!(values("gridAfter", "val"), ["1"]);
    assert_eq!(values("wAfter", "w"), ["2000"]);
    assert_eq!(values("gridSpan", "val"), ["2", "2"]);
    assert_eq!(values("tcW", "w"), ["3000", "2000", "3000"]);
    Ok(())
}

#[test]
fn a_cell_without_its_last_end_runs_on_into_what_follows_as_in_word() -> Result<()> {
    use ReviewDecision::{Accept, Reject};
    let p = |indent: u32, text: &str| paragraph(indent, "", "", &run(text));
    let both = |end: &str| [p(100, "AA"), paragraph(200, end, "", &run("BB"))].concat();
    let gone = [p(100, "AA"), paragraph(200, "del", "", &deleted("BB"))].concat();
    let only = paragraph(200, "del", "", &run("BB"));
    let empty = paragraph(200, "del", "", "");
    let below = || row("", &[p(60, "21"), p(70, "22")]);
    let grid = |cell: String| table(&[row("", &[cell, p(50, "12")]), below()]);
    for (name, body, decision, expected, size) in [
        (
            "the only cell of a table",
            table(&[row("", &[both("del")])]),
            Accept,
            "00 0 | AA 100 | BBCC 300 | EE 0",
            None,
        ),
        (
            "the first of two cells",
            table(&[row("", &[both("del"), p(50, "C2")])]),
            Accept,
            "00 0 | AA 100 | BBC2 50 | CC 300 | EE 0",
            Some((1, 1)),
        ),
        (
            "the first of two rows",
            table(&[row("", &[both("del")]), row("", &[p(50, "R2")])]),
            Accept,
            "00 0 | AA 100 | BBR2 50 | CC 300 | EE 0",
            Some((1, 1)),
        ),
        (
            "the last of two rows",
            table(&[row("", &[p(50, "R1")]), row("", &[both("del")])]),
            Accept,
            "00 0 | R1 50 | AA 100 | BBCC 300 | EE 0",
            Some((1, 1)),
        ),
        (
            "a cell of a grid",
            grid(both("del")),
            Accept,
            "00 0 | AA 100 | BB12 50 | 21 60 | 22 70 | CC 300 | EE 0",
            Some((2, 2)),
        ),
        (
            "its only paragraph",
            grid(only),
            Accept,
            "00 0 | BB12 50 | 21 60 | 22 70 | CC 300 | EE 0",
            Some((2, 2)),
        ),
        (
            "its only paragraph is empty",
            grid(empty),
            Accept,
            "00 0 | 12 50 | 21 60 | 22 70 | CC 300 | EE 0",
            Some((2, 2)),
        ),
        (
            "the text before the end is removed as well",
            grid(gone),
            Accept,
            "00 0 | AA 100 | 12 50 | 21 60 | 22 70 | CC 300 | EE 0",
            Some((2, 2)),
        ),
        (
            "the end was inserted in one cell alone",
            grid(both("ins")),
            Reject,
            "00 0 | AA 100 | BB 200 | 12 50 | 21 60 | 22 70 | CC 300 | EE 0",
            Some((2, 2)),
        ),
        (
            "the ends of all cells were inserted",
            table(&[
                row("", &[both("ins"), paragraph(50, "ins", "", &run("12"))]),
                below(),
            ]),
            Reject,
            "00 0 | AA 100 | BB1221 60 | 22 70 | CC 300 | EE 0",
            Some((1, 2)),
        ),
    ] {
        let (book, doc) = open(&body)?;
        let start = doc.snapshot()?;
        assert!(editable(start.model()), "{name}");
        let before = shown(start.model())?;
        let check = |model: &Model, way: &str| -> Result<()> {
            assert_eq!(shown(model)?, expected, "{name} {way}");
            let mut sizes = model.walk().filter_map(|id| match model.object(id) {
                Ok(Object::Table(table)) => Some((table.rows(), table.columns())),
                _ => None,
            });
            assert_eq!(sizes.next(), size, "{name} {way}");
            Ok(())
        };
        let decided = doc.review(start.version(), None, decision)?;
        check(decided.model(), "decided")?;
        let saved = book.encode(&decided);
        let saved = saved.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let (copy, again) = Package::open(&saved)?;
        check(again.snapshot()?.model(), "saved")?;
        let xml = part(&copy, MAIN)?;
        assert!(!xml.contains("w:author="), "{name}: {xml}");
        assert_eq!(xml.matches("shimmer").count(), xml.matches("<w:r>").count());
        let undone = doc.undo(decided.version())?;
        assert_eq!(shown(undone.model())?, before, "{name}");
        // The other decision only takes the mark away.
        let other = if decision == Accept { Reject } else { Accept };
        let kept = doc.review(undone.version(), None, other)?;
        let (_, again) = Package::open(&book.encode(&kept)?)?;
        let text = before.replace(['+', '-'], "");
        let found = shown(again.snapshot()?.model())?;
        if name != "the text before the end is removed as well" {
            assert_eq!(found, text, "{name}");
        }
    }
    Ok(())
}
