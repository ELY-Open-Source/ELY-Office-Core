//! Comments on changed text with the marks that Word 16.0.20625 writes, and what becomes of them.
use super::ends::{by, deleted, inserted, run};
use super::*;
use eoc_model::EditTarget;

const COMMENTS: &str = "word/comments1.xml";

fn starts() -> String {
    r#"<w:commentRangeStart w:id="7"/><w:commentRangeStart w:id="8"/>"#.to_owned()
}

/// The ends of the comment and of its answer, each with its reference.
fn ends(ids: [i64; 2]) -> String {
    let mark = |id: i64| {
        format!(r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#)
    };
    ids.map(mark).concat()
}

/// A removal that reaches the end of the comment and holds its references.
fn holding(text: &str) -> String {
    deleted(text).replace("</w:del>", &(ends([7, 8]) + "</w:del>"))
}

fn p(end: &str, inner: &str) -> String {
    let mark = match end {
        "" => String::new(),
        tag => format!("<w:pPr><w:rPr><w:{tag} {}/></w:rPr></w:pPr>", by("First")),
    };
    format!("<w:p>{mark}{inner}</w:p>")
}

/// A document whose comment 7 has the answer 8.
fn file(body: &str) -> Result<(Package, eoc_model::Document)> {
    let class = Transitional;
    let mut parts = fixture(class, body)?;
    let w14 = "http://schemas.microsoft.com/office/word/2010/wordml";
    let note = |id: i64, text: &str| {
        format!(
            r#"<w:comment w:id="{id}" w:author="EOC" w:date="2024-01-01T00:00:00Z" w:initials="E"><w:p w14:paraId="0000000{id}" w14:textId="77777777" w:rsidR="00A1"><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
        )
    };
    let notes = format!(
        r#"<w:comments xmlns:w="{}" xmlns:w14="{w14}">{}{}</w:comments>"#,
        class.word(),
        note(7, "C1"),
        note(8, "R1")
    );
    let w15 = crate::opc::relationship::COMMENT_EX_NS;
    let threads = format!(
        r#"<w15:commentsEx xmlns:w15="{w15}"><w15:commentEx w15:paraId="00000007" w15:done="0"/><w15:commentEx w15:paraId="00000008" w15:paraIdParent="00000007" w15:done="0"/></w15:commentsEx>"#
    );
    for (name, text) in [("comments", notes), ("commentsExtended", threads)] {
        let base = parts.clone();
        crate::opc::attach_word_xml(&Opc::open(&base)?, &mut parts, name, text)?;
    }
    Package::open(&parts.encode()?)
}

/// The text of the document, and the text under its comment with the number of answers.
fn shown(model: &Model) -> Result<(String, Option<(String, usize)>)> {
    let mut text = Vec::new();
    for id in model.walk() {
        assert_eq!(model.capability(id)?, Capability::Editable);
        if matches!(model.object(id)?, Object::Paragraph(_)) {
            text.push(model_text(model, id)?.to_owned());
        }
    }
    let mut all = model.comments();
    let found = all.next();
    assert!(all.next().is_none());
    let found = found.map(|(key, comment)| -> Result<_> {
        let CommentTarget::Text { paragraph, bytes } = &comment.target else {
            return Err(Error::InvalidPackage);
        };
        let text = model_text(model, *paragraph)?[bytes.clone()].to_owned();
        Ok((text, model.comment_thread(key)?.replies.len()))
    });
    Ok((text.join("|"), found.transpose()?))
}

type Case<'a> = (
    &'a str,
    String,
    (&'a str, Option<&'a str>),
    (&'a str, Option<&'a str>),
);

#[test]
fn a_decision_leaves_of_a_comment_what_word_leaves() -> Result<()> {
    let (start, end) = (starts(), ends([7, 8]));
    let tail = p("", &run("End"));
    let cell = |inner: String| format!("<w:tc><w:tcPr/>{inner}</w:tc>");
    let row = |mark: String, cells: [String; 2]| {
        format!("<w:tr>{mark}{}</w:tr>", cells.map(cell).concat())
    };
    let rows = [
        row(String::new(), ["11", "12"].map(|text| p("", &run(text)))),
        row(
            format!("<w:trPr><w:del {}/></w:trPr>", by("First")),
            [
                p("del", &[start.clone(), holding("21")].concat()),
                p("del", &deleted("22")),
            ],
        ),
    ];
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="900"/><w:gridCol w:w="900"/></w:tblGrid>{}</w:tbl>"#,
        rows.concat()
    );
    let line = |inner: &[&str]| p("", &[&[run("A").as_str()], inner].concat().concat());
    let cases: [Case<'_>; 9] = [
        (
            "removed text alone",
            line(&[&start, &holding("xx"), &run("B")]),
            ("AB|End", None),
            ("AxxB|End", Some("xx")),
        ),
        (
            "removed text alone, the reference behind it",
            line(&[&start, &deleted("xx"), &end, &run("B")]),
            ("AB|End", None),
            ("AxxB|End", Some("xx")),
        ),
        (
            "text behind it stays",
            line(&[&start, &deleted("xx"), &run("KK"), &end, &run("B")]),
            ("AKKB|End", Some("KK")),
            ("AxxKKB|End", Some("xxKK")),
        ),
        (
            "text before it stays, but not the reference",
            line(&[&start, &run("KK"), &holding("xx"), &run("B")]),
            ("AKKB|End", None),
            ("AKKxxB|End", Some("KKxx")),
        ),
        (
            "text before it stays with the reference",
            line(&[&start, &run("KK"), &deleted("xx"), &end, &run("B")]),
            ("AKKB|End", Some("KK")),
            ("AKKxxB|End", Some("KKxx")),
        ),
        (
            "a whole paragraph",
            p("del", &[start.clone(), holding("xx")].concat()),
            ("End", None),
            ("xx|End", Some("xx")),
        ),
        (
            "a row of a table",
            table,
            ("11|12|End", None),
            ("11|12|21|22|End", Some("21")),
        ),
        (
            "inserted text",
            line(&[&start, &inserted("xx"), &end, &run("B")]),
            ("AxxB|End", Some("xx")),
            ("AB|End", None),
        ),
        (
            "removed text beside the comment",
            line(&[&deleted("yy"), &start, &run("KK"), &end, &deleted("zz")]),
            ("AKK|End", Some("KK")),
            ("AyyKKzz|End", Some("KK")),
        ),
    ];
    for (name, body, accepted, rejected) in cases {
        let (book, doc) = file(&[body, tail.clone()].concat())?;
        let original = part(&book, MAIN)?;
        let start = doc.snapshot()?;
        let mut keys = BTreeSet::new();
        for id in start.model().walk() {
            keys.extend(start.model().revisions(id)?.iter().map(|change| change.id));
        }
        assert!(!keys.is_empty(), "{name}");
        assert_eq!(part_of(&book, &start)?, original, "{name}");
        // All at once, or the only entry alone.
        let one = (keys.len() == 1).then(|| keys.first().copied()).flatten();
        for key in [None, one] {
            for (decision, (text, under)) in [
                (ReviewDecision::Accept, accepted),
                (ReviewDecision::Reject, rejected),
            ] {
                let now = doc.snapshot()?;
                let decided = doc.review(now.version(), key, decision)?;
                let expected = (text.to_owned(), under.map(|under| (under.to_owned(), 1)));
                assert_eq!(shown(decided.model())?, expected, "{name} {decision:?}");
                let saved = book.encode(&decided);
                let saved = saved.unwrap_or_else(|error| panic!("{name} {decision:?}: {error:?}"));
                let (copy, again) = Package::open(&saved)?;
                let found = again.snapshot()?;
                assert_eq!(shown(found.model())?, expected, "{name} {decision:?}");
                let (main, notes) = (part(&copy, MAIN)?, part(&copy, COMMENTS)?);
                let count = if under.is_some() { 2 } else { 0 };
                for tag in ["commentRangeStart", "commentRangeEnd", "commentReference"] {
                    let tag = format!("<w:{tag} ");
                    assert_eq!(
                        main.matches(&tag).count(),
                        count,
                        "{name} {decision:?}: {main}"
                    );
                }
                assert_eq!(
                    notes.matches("<w:comment ").count(),
                    count,
                    "{name}: {notes}"
                );
                let undone = doc.undo(decided.version())?;
                assert_eq!(part_of(&book, &undone)?, original, "{name}");
            }
        }
    }
    Ok(())
}

fn part_of(book: &Package, state: &eoc_model::Snapshot) -> Result<String> {
    Ok(part(&Package::open(&book.encode(state)?)?.0, MAIN)?.to_owned())
}

#[test]
fn a_tracked_removal_takes_the_reference_in_as_word_does() -> Result<()> {
    let body = |inner: &[&str]| p("", &[&[run("A").as_str()], inner].concat().concat());
    let (start, end) = (starts(), ends([7, 8]));
    let (book, doc) = file(&body(&[&start, &run("KKxx"), &end, &run("B")]))?;
    // The removed bytes, and whether the marks lie in the removal then.
    for (bytes, inside) in [(3..5, true), (1..5, true), (1..3, false), (2..4, false)] {
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let open = doc.track_text(base.version(), id, bytes.clone(), "", AUTHOR, Some(TIME))?;
        let (copy, again) = Package::open(&book.encode(&open)?)?;
        let xml = part(&copy, MAIN)?;
        let close = xml.find("</w:del>").ok_or(Error::InvalidPackage)?;
        let places: Vec<_> = [7, 8]
            .into_iter()
            .flat_map(|id| {
                [
                    format!(r#"<w:commentRangeEnd w:id="{id}"/>"#),
                    format!(r#"<w:commentReference w:id="{id}"/>"#),
                ]
            })
            .map(|mark| xml.find(&mark).ok_or(Error::InvalidPackage))
            .collect::<Result<_>>()?;
        assert!(places.is_sorted(), "{bytes:?}: {xml}");
        assert!(
            places.iter().all(|at| (*at < close) == inside),
            "{bytes:?}: {xml}"
        );
        let state = again.snapshot()?;
        assert_eq!(shown(state.model())?, shown(open.model())?);
        let back = again.review(state.version(), None, ReviewDecision::Reject)?;
        let expected = ("AKKxxB".to_owned(), Some(("KKxx".to_owned(), 1)));
        assert_eq!(shown(back.model())?, expected);
        let (_, last) = Package::open(&copy.encode(&back)?)?;
        assert_eq!(shown(last.snapshot()?.model())?, expected);
        doc.undo(open.version())?;
    }
    Ok(())
}

#[test]
fn a_new_answer_is_marked_in_the_text_because_word_shows_no_other() -> Result<()> {
    let (start, end) = (starts(), ends([7, 8]));
    let body = p(
        "",
        &[&run("A"), &start, &run("KK"), &end, &run("B")]
            .map(String::as_str)
            .concat(),
    );
    let (book, doc) = file(&body)?;
    let base = doc.snapshot()?;
    let key = base
        .model()
        .comments()
        .next()
        .ok_or(Error::InvalidPackage)?
        .0;
    let answered = doc.edit(base.version(), |tx| {
        tx.reply_to_comment(
            key,
            CommentReply {
                author: AUTHOR.into(),
                text: NEW.into(),
                created_unix_ms: TIME,
                parent: None,
            },
        )
        .map(drop)
    })?;
    let (copy, again) = Package::open(&book.encode(&answered)?)?;
    let xml = part(&copy, MAIN)?;
    let tree = xml::parse(xml)?;
    let w = Transitional.word();
    let of = |tag: &str| -> Vec<&str> {
        let nodes = tree.descendants().filter(|n| n.has_tag_name((w, tag)));
        nodes.filter_map(|n| n.attribute((w, "id"))).collect()
    };
    let notes = part(&copy, COMMENTS)?;
    let notes = xml::parse(notes)?;
    let listed: Vec<_> = notes
        .descendants()
        .filter_map(|n| {
            n.has_tag_name((w, "comment"))
                .then(|| n.attribute((w, "id")))?
        })
        .collect();
    assert_eq!(listed.len(), 3);
    for tag in ["commentRangeStart", "commentRangeEnd", "commentReference"] {
        assert_eq!(of(tag), listed, "{tag}: {xml}");
    }
    let state = again.snapshot()?;
    assert_eq!(shown(state.model())?.1, Some(("KK".to_owned(), 2)));
    // Typing beside the comment keeps the marks of every answer.
    let id = state.model().order()[0];
    let typed = again.edit(state.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "x")])
    })?;
    let (last, _) = Package::open(&copy.encode(&typed)?)?;
    assert_eq!(
        part(&last, MAIN)?.matches("<w:commentReference ").count(),
        3
    );
    Ok(())
}

#[test]
fn a_removed_paragraph_takes_its_changes_and_comments_out_of_the_file() -> Result<()> {
    let (start, end) = (starts(), ends([7, 8]));
    let held = p(
        "del",
        &[start, inserted("new"), run("KK"), deleted("xx"), end].concat(),
    );
    let body = [p("", &run("First")), held, p("", &run("End"))].concat();
    let (book, doc) = file(&body)?;
    let base = doc.snapshot()?;
    let id = base.model().order()[1];
    let gone = doc.edit(base.version(), |tx| tx.remove(id).map(drop))?;
    let (copy, again) = Package::open(&book.encode(&gone)?)?;
    assert_eq!(
        shown(again.snapshot()?.model())?,
        ("First|End".to_owned(), None)
    );
    let main = part(&copy, MAIN)?;
    assert!(
        !main.contains("comment") && !main.contains("w:author="),
        "{main}"
    );
    assert!(!part(&copy, COMMENTS)?.contains("<w:comment "));
    let back = doc.undo(gone.version())?;
    assert_eq!(part_of(&book, &back)?, part(&book, MAIN)?);
    Ok(())
}

#[test]
fn plain_removal_is_saved_with_what_word_leaves_of_the_comment() -> Result<()> {
    type Edit =
        fn(&mut eoc_model::Transaction<'_>, &[ObjectId]) -> std::result::Result<(), ModelError>;
    let (start, end) = (starts(), ends([7, 8]));
    let cell = |inner: String| format!("<w:tc><w:tcPr/>{}</w:tc>", p("", &inner));
    let rows = [
        [run("11"), run("12")],
        [[start.clone(), run("21"), end.clone()].concat(), run("22")],
        [run("31"), run("32")],
    ];
    let rows = rows.map(|cells| format!("<w:tr>{}</w:tr>", cells.map(cell).concat()));
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="900"/><w:gridCol w:w="900"/></w:tblGrid>{}</w:tbl>"#,
        rows.concat()
    );
    let line = |parts: &[&str]| p("", &parts.concat());
    let (aa, xx, kk) = (run("AA"), run("xxxx"), run("KK"));
    let cases: [(&str, String, Edit, &str, Option<&str>); 13] = [
        (
            "all of it",
            line(&[&aa, &start, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "")]),
            "First|AAKK|End",
            None,
        ),
        (
            "its start",
            line(&[&aa, &start, &xx, &kk, &end]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "")]),
            "First|AAKK|End",
            Some("KK"),
        ),
        (
            "its end",
            line(&[&start, &aa, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "")]),
            "First|AAKK|End",
            Some("AA"),
        ),
        (
            "more than it",
            line(&[&aa, &start, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(1..7, "")]),
            "First|AK|End",
            None,
        ),
        (
            "typed over",
            line(&[&aa, &start, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "new")]),
            "First|AAnewKK|End",
            None,
        ),
        (
            "typed over in the middle",
            line(&[&start, &aa, &xx, &kk, &end]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "new")]),
            "First|AAnewKK|End",
            Some("AAnewKK"),
        ),
        (
            "typed over its end",
            line(&[&start, &aa, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "new")]),
            "First|AAnewKK|End",
            Some("AA"),
        ),
        (
            "typed over its start",
            line(&[&aa, &start, &xx, &kk, &end]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(2..6, "new")]),
            "First|AAnewKK|End",
            Some("KK"),
        ),
        (
            "typed across its end",
            line(&[&start, &aa, &xx, &end, &kk]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(4..7, "new")]),
            "First|AAxxnewK|End",
            Some("AAxx"),
        ),
        (
            "typed across its start",
            line(&[&aa, &start, &xx, &kk, &end]),
            |tx, ids| tx.replace_utf8(EditTarget::Object(ids[1]), &[(1..4, "new")]),
            "First|AnewxxKK|End",
            Some("xxKK"),
        ),
        (
            "the paragraph",
            line(&[&aa, &start, &xx, &end, &kk]),
            |tx, ids| tx.remove(ids[1]).map(drop),
            "First|End",
            None,
        ),
        (
            "the row",
            table.clone(),
            |tx, ids| tx.delete_table_rows(ids[1], 1, 1),
            "First|11|12|31|32|End",
            None,
        ),
        (
            "the table",
            table,
            |tx, ids| tx.remove(ids[1]).map(drop),
            "First|End",
            None,
        ),
    ];
    for (name, middle, edit, text, under) in cases {
        let body = [p("", &run("First")), middle, p("", &run("End"))].concat();
        let (book, doc) = file(&body)?;
        let base = doc.snapshot()?;
        let original = part_of(&book, &base)?;
        let ids = base.model().order().to_vec();
        let edited = doc.edit(base.version(), |tx| edit(tx, &ids))?;
        let expected = (text.to_owned(), under.map(|under| (under.to_owned(), 1)));
        assert_eq!(shown(edited.model())?, expected, "{name}");
        let saved = book.encode(&edited);
        let saved = saved.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let (copy, again) = Package::open(&saved)?;
        assert_eq!(shown(again.snapshot()?.model())?, expected, "{name}");
        let count = if under.is_some() { 2 } else { 0 };
        let main = part(&copy, MAIN)?;
        assert_eq!(
            main.matches("<w:commentReference ").count(),
            count,
            "{name}: {main}"
        );
        assert_eq!(
            part(&copy, COMMENTS)?.matches("<w:comment ").count(),
            count,
            "{name}"
        );
        // Undo brings the comment back with its answer and all marks, also after that save.
        let back = doc.undo(edited.version())?;
        assert_eq!(shown(back.model())?, shown(base.model())?, "{name}");
        assert_eq!(part_of(&book, &back)?, original, "{name}");
        let (copy, _) = Package::open(&book.encode(&back)?)?;
        assert_eq!(
            part(&copy, COMMENTS)?.matches("<w:comment ").count(),
            2,
            "{name}"
        );
    }
    Ok(())
}
