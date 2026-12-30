use super::*;
use eoc::{
    Direction, EditTarget, FindError, FindScope, Position, Search, SearchError, SearchOptions,
};
use eoc_model::{Alignment, DiagnosticKind, Format, Location, ParagraphFormat, TextFormat};
use std::num::NonZeroU32;

const RUNS: [(&str, &str); 6] = [
    ("A", "Xa"),
    ("B", "b1"),
    ("C", "2"),
    ("D", "3a"),
    ("E", "bA"),
    ("F", "bY"),
];

fn styled_input(format: FileFormat) -> Result<(Vec<u8>, &'static str)> {
    match format {
        Docx(class) => {
            let runs = RUNS
                .iter()
                .map(|(name, text)| {
                    format!(
                        r#"<d:r><d:rPr><d:rFonts d:ascii="{name}" d:eastAsia="{name}"/></d:rPr><d:t>{text}</d:t></d:r>"#
                    )
                })
                .collect::<String>();
            let bytes = doc_with_tail(class, &format!("<d:p>{runs}</d:p>"), "")?;
            Ok((bytes, "entry/body.xml"))
        }
        Odt(_) => {
            let main = "content.xml";
            let mut session = Session::default();
            let id = session.create(format)?;
            let blank = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
            let mut styles = String::new();
            let mut spans = String::new();
            for (name, text) in RUNS {
                styles.push_str(&format!(
                    r#"<s:style s:name="{name}" s:family="text"><s:text-properties fo:font-family="{name}" s:font-family-asian="{name}"/></s:style>"#
                ));
                spans.push_str(&format!(
                    r#"<text:span text:style-name="{name}">{text}</text:span>"#
                ));
            }
            let content = part(&blank, main)?
                .replace(
                    "<office:body>",
                    &format!(
                        r#"<office:automatic-styles xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
                        xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">{styles}</office:automatic-styles><office:body>"#
                    ),
                )
                .replace(
                    "<text:p/>",
                    &format!("<text:p>{ORIGINAL}</text:p><text:p>{spans}</text:p>"),
                );
            Ok((with_parts(&blank, &[(main, content.as_bytes())])?, main))
        }
        _ => Err(Error::Unsupported),
    }
}

fn check_runs(snapshot: &Snapshot, runs: &[(&str, &str)]) -> Result<ObjectId> {
    let model = snapshot.model();
    let &[other, object] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(EditTarget::Object(other).text(model)?, ORIGINAL);
    let value = EditTarget::Object(object).text(model)?;
    let issues = snapshot.diagnostics(&Default::default())?;
    assert_eq!(issues.len(), runs.len());
    let mut start = 0;
    for (issue, &(family, text)) in issues.iter().zip(runs) {
        let end = start + text.len();
        assert_eq!(value.get(start..end), Some(text));
        assert_eq!(issue.kind, DiagnosticKind::MissingFont);
        assert_eq!(
            issue.location,
            Location::Text {
                object,
                bytes: start..end,
                family: family.into(),
            }
        );
        start = end;
    }
    assert_eq!(start, value.len());
    Ok(object)
}

#[test]
fn adjacent_and_separate_matches_keep_their_fonts_through_undo_and_reopen() -> Result<()> {
    let search = Search::new(
        "(a)(b)",
        SearchOptions {
            direction: Direction::Backward,
            regex: true,
            ..Default::default()
        },
    )
    .unwrap();
    let expected = [
        ("A", "Xa初"),
        ("B", "1"),
        ("C", "2"),
        ("D", "3a初"),
        ("E", "A初"),
        ("F", "Y"),
    ];
    for format in formats().filter(|f| f.app() == Doc) {
        let (input, main) = styled_input(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let target = EditTarget::Object(check_runs(&before, &RUNS)?);
        let found = session
            .find_text(before.version(), &search, FindScope::Document, || false)
            .unwrap();
        assert_eq!(
            found
                .iter()
                .map(|m| (m.target, m.bytes()))
                .collect::<Vec<_>>(),
            [(target, 8..10), (target, 6..8), (target, 1..3)]
        );
        let replacement = "${1}初";
        let mut probes = 0;
        let (edited, count) = session
            .replace_all(
                before.version(),
                &search,
                FindScope::Document,
                replacement,
                || {
                    probes += 1;
                    false
                },
            )
            .unwrap();
        assert_eq!(count, 3);
        check_runs(&edited, &expected)?;
        assert!(doc.is_modified()?);
        let undone = doc.undo(edited.version())?;
        assert_eq!(undone.content_id(), before.content_id());
        assert!(!doc.can_undo(undone.version())?);
        assert!(!doc.is_modified()?);
        check_runs(&undone, &RUNS)?;

        // Cancel at the last checkpoint of the same edit with redo still available.
        let cancelled = session.replace_all(
            undone.version(),
            &search,
            FindScope::Document,
            replacement,
            || {
                probes -= 1;
                probes == 0
            },
        );
        assert!(matches!(
            cancelled,
            Err(FindError::Search(SearchError::Cancelled))
        ));
        assert_eq!(doc.snapshot()?.version(), undone.version());
        assert!(!doc.is_modified()?);
        assert_eq!(
            part(&session.encode(&undone, SaveTarget::NewFile)?, main)?,
            part(&input, main)?
        );
        let redone = doc.redo(undone.version())?;
        assert_eq!(redone.content_id(), edited.content_id());
        let saved = session.encode(&redone, SaveTarget::NewFile)?;
        doc.mark_saved(&redone)?;
        assert!(!doc.is_modified()?);
        let reopened = session.open_bytes(&saved)?;
        assert_eq!(session.input(reopened)?, Input::Document(format));
        check_runs(&session.document(reopened)?.snapshot()?, &expected)?;
    }
    Ok(())
}

#[test]
fn empty_matches_insert_once_per_boundary_in_the_selected_runs() -> Result<()> {
    let search = Search::new(
        "",
        SearchOptions {
            regex: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut expected = RUNS;
    expected[0].1 = "X0a0";
    expected[1].1 = "b01";
    for format in formats().filter(|f| f.app() == Doc) {
        let (input, _) = styled_input(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let before = session.document(id)?.snapshot()?;
        let scope = FindScope::Range {
            target: EditTarget::Object(check_runs(&before, &RUNS)?),
            positions: Position::Utf8(1)..Position::Grapheme(3),
        };
        let (edited, count) = session
            .replace_all(before.version(), &search, scope, "0", || false)
            .unwrap();
        assert_eq!(count, 3);
        check_runs(&edited, &expected)?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&saved)?;
        check_runs(&session.document(reopened)?.snapshot()?, &expected)?;
    }
    Ok(())
}

fn check_docx_properties(xml: &str) -> Result<()> {
    let tree = roxmltree::Document::parse(xml).map_err(|_| Error::InvalidXml)?;
    let w = tree
        .root_element()
        .tag_name()
        .namespace()
        .ok_or(Error::InvalidXml)?;
    let p = tree
        .descendants()
        .filter(|n| n.has_tag_name((w, "p")))
        .nth(1)
        .ok_or(Error::InvalidXml)?;
    assert!(p.descendants().any(|n| n.has_tag_name((w, "keepNext"))));
    for (name, value) in [("jc", "both"), ("outlineLvl", "1")] {
        let mut props = p.descendants().filter(|n| n.has_tag_name((w, name)));
        assert_eq!(
            props.next().and_then(|n| n.attribute((w, "val"))),
            Some(value)
        );
        assert!(props.next().is_none());
    }
    let mut styled = String::new();
    for run in p.children().filter(|n| n.has_tag_name((w, "r"))) {
        let text = run
            .children()
            .filter(|n| n.has_tag_name((w, "t")))
            .filter_map(|n| n.text())
            .collect::<String>();
        let selected = text.contains(['初', '版']);
        if selected {
            styled.push_str(&text);
        }
        let prop = |name: &str| run.descendants().find(|n| n.has_tag_name((w, name)));
        let value = |name: &str| prop(name).and_then(|n| n.attribute((w, "val")));
        for name in ["b", "i"] {
            assert_eq!(prop(name).is_some(), selected);
            assert!(matches!(value(name), None | Some("1" | "true" | "on")));
        }
        assert_eq!(value("sz"), selected.then_some("24"));
        assert_eq!(
            value("color").map(str::to_ascii_uppercase).as_deref(),
            selected.then_some("C60000")
        );
    }
    assert_eq!(styled, "初版");
    Ok(())
}

#[test]
fn docx_direct_formatting_and_paragraph_properties_share_one_undo_step() -> Result<()> {
    let tail = r#"<d:p><d:pPr><d:keepNext/><d:jc d:val="center"/><d:outlineLvl d:val="0"/></d:pPr>
        <d:r><d:rPr><d:rFonts d:ascii="A" d:eastAsia="A"/></d:rPr><d:t>X初</d:t></d:r>
        <d:r><d:rPr><d:rFonts d:ascii="B" d:eastAsia="B"/></d:rPr><d:t>版Y</d:t></d:r></d:p>"#;
    let original = ParagraphFormat {
        heading_level: NonZeroU32::new(1),
        alignment: Some(Alignment::Center),
    };
    let paragraph = ParagraphFormat {
        heading_level: NonZeroU32::new(2),
        alignment: Some(Alignment::Justify),
    };
    let selection = TextFormat {
        bytes: 1.."X初版".len(),
        format: Format {
            bold: Some(true),
            italic: Some(true),
            font_family: Some("C".into()),
            font_size_hundredths_pt: NonZeroU32::new(1200),
            color_rgb: Some([0xc6, 0, 0]),
            ..Default::default()
        },
    };
    let initial = [("A", "X初"), ("B", "版Y")];
    let formatted = [("A", "X"), ("C", "初版"), ("B", "Y")];
    for class in [Strict, Transitional] {
        let input = doc_with_tail(class, tail, "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let object = check_runs(&before, &initial)?;
        assert_eq!(before.model().paragraph_format(object)?, original);
        assert!(before.model().text_formats(object)?.is_empty());
        let failed = doc.edit(before.version(), |tx| {
            tx.set_paragraph_format(object, paragraph)?;
            tx.set_text_format(object, 1..2, selection.format.clone())
        });
        assert!(matches!(failed, Err(ModelError::InvalidLocation)));
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert!(!doc.is_modified()?);
        let edited = doc.edit(before.version(), |tx| {
            tx.set_paragraph_format(object, paragraph)?;
            tx.set_text_format(object, selection.bytes.clone(), selection.format.clone())
        })?;
        assert_eq!(edited.model().paragraph_format(object)?, paragraph);
        assert_eq!(
            edited.model().text_formats(object)?,
            std::slice::from_ref(&selection)
        );
        check_runs(&edited, &formatted)?;
        assert!(doc.is_modified()?);
        let undone = doc.undo(edited.version())?;
        assert!(!doc.can_undo(undone.version())?);
        assert!(!doc.is_modified()?);
        assert_eq!(undone.model().paragraph_format(object)?, original);
        assert!(undone.model().text_formats(object)?.is_empty());
        check_runs(&undone, &initial)?;
        let main = "entry/body.xml";
        assert_eq!(
            part(&session.encode(&undone, SaveTarget::NewFile)?, main)?,
            part(&input, main)?
        );
        let redone = doc.redo(undone.version())?;
        let saved = session.encode(&redone, SaveTarget::NewFile)?;
        check_docx_properties(&part(&saved, main)?)?;
        let reopened = session.open_bytes(&saved)?;
        assert_eq!(session.input(reopened)?, Input::Document(Docx(class)));
        let opened = session.document(reopened)?.snapshot()?;
        let object = check_runs(&opened, &formatted)?;
        assert_eq!(opened.model().paragraph_format(object)?, paragraph);
        assert_eq!(
            opened.model().text_formats(object)?,
            std::slice::from_ref(&selection)
        );
    }
    Ok(())
}
