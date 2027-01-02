use super::word_settings::fixture;
use super::*;
use eoc::doc::{OutputPage, PrintOptions, paginate};
use eoc::text::{Fonts, TextStyle};
use eoc_model::{
    Break, Capability, Column, EMU_PER_TWIP, EditTarget, EndnotePosition, FootnotePosition, Note,
    NoteNumbering, NoteRestart, NumberFormat, Orientation, PageAlignment, ParagraphProperties,
    ReferenceKind, Section, SectionBreak, TextReference,
};

const MAIN: &str = "entry/body.xml";
const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
const LAST: &str = "<d:lastRenderedPageBreak/>";

fn preview(snapshot: &Snapshot) -> Vec<OutputPage> {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    paginate(snapshot, &mut fonts, &options).unwrap()
}

fn properties(snapshot: &Snapshot, index: usize) -> Result<&ParagraphProperties> {
    let model = snapshot.model();
    Ok(model.paragraph_properties(model.order()[index])?)
}

fn section(snapshot: &Snapshot, index: usize) -> Result<&Section> {
    properties(snapshot, index)?
        .section
        .as_deref()
        .ok_or(Error::InvalidPackage)
}

fn text(page: &OutputPage) -> String {
    page.lines
        .iter()
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

#[test]
fn stale_and_duplicate_last_rendered_breaks_survive_edits_but_only_a_manual_break_splits_the_page()
-> Result<()> {
    let body = format!(
        r#"<d:p><d:r>{LAST}<d:t>A</d:t>{LAST}{LAST}<d:t>B</d:t>{LAST}</d:r></d:p>
        <d:p><d:r><d:t>C</d:t>{LAST}</d:r><d:r>{LAST}</d:r><d:r>{LAST}<d:t>D</d:t></d:r></d:p>
        <d:p><d:r><d:t>E</d:t>{LAST}<d:br d:type="page"/>{LAST}<d:t>F</d:t></d:r></d:p>"#
    );
    for class in [Strict, Transitional] {
        let bytes = fixture(class, &body, "", "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let ids = original.model().order();
        assert_eq!(ids.len(), 3);
        for &id in ids {
            assert_eq!(original.model().capability(id)?, Capability::Editable);
        }
        assert!(properties(&original, 0)?.breaks.is_empty());
        assert!(properties(&original, 1)?.breaks.is_empty());
        assert_eq!(properties(&original, 2)?.breaks, [(1, Break::Page)]);
        let pages = preview(&original);
        assert_eq!(pages.len(), 2);
        assert_eq!(text(&pages[0]), "ABCDE\n");
        assert_eq!(text(&pages[1]), "F");
        let local = doc.edit(original.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(ids[0]), &[(1..2, "X")])
        })?;
        let encoded = session.encode(&local, SaveTarget::NewFile)?;
        assert_eq!(
            part(&encoded, MAIN)?,
            part(&bytes, MAIN)?.replace(">B<", ">X<")
        );
        let changed = doc.edit(local.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(ids[0]), &[(0..2, "12")])?;
            tx.replace(ids[1], Object::Paragraph("34".into()))
        })?;
        let encoded = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&encoded, MAIN)?;
        assert_eq!(xml.matches(LAST).count(), body.matches(LAST).count());
        assert!(xml.contains(r#"<d:br d:type="page"/>"#));
        let (_, reopened) = Package::open(&encoded)?;
        let copy = reopened.snapshot()?;
        assert_eq!(properties(&copy, 2)?.breaks, [(1, Break::Page)]);
        let pages = preview(&copy);
        assert_eq!(pages.len(), 2);
        assert_eq!(text(&pages[0]), "1234E\n");
        assert_eq!(text(&pages[1]), "F");
        let restored = doc.undo(changed.version())?;
        let restored = session.encode(&restored, SaveTarget::NewFile)?;
        assert_eq!(
            part(&restored, MAIN)?,
            part(&bytes, MAIN)?.replace(">B<", ">X<")
        );
    }
    Ok(())
}

#[test]
fn only_empty_page_hints_are_transparent_to_cross_run_replacements() -> Result<()> {
    let body =
        r#"<d:p><d:r><d:t>A</d:t><d:lastRenderedPageBreak x:k='1'/><d:t>B</d:t></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let bytes = fixture(class, body, "", "")?;
        let (package, doc) = Package::open(&bytes)?;
        let before = doc.snapshot()?;
        let target = EditTarget::Object(before.model().order()[0]);
        let edited = doc.edit(before.version(), |tx| {
            tx.replace_utf8(target, &[(0..2, "XY")])
        })?;
        assert_eq!(package.encode(&edited), Err(Error::Unrepresentable));
        let restored = doc.undo(edited.version())?;
        assert_eq!(
            part(&package.encode(&restored)?, MAIN)?,
            part(&bytes, MAIN)?
        );
    }
    Ok(())
}

fn check_alignment(snapshot: &Snapshot, alignment: PageAlignment) -> Result<()> {
    assert_eq!(section(snapshot, 0)?.vertical_alignment, alignment);
    let pages = preview(snapshot);
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert_eq!(page.lines.len(), 2);
    let first = &page.lines[0];
    let last = &page.lines[1];
    let margin = 1440 * EMU_PER_TWIP;
    let spare = page.height - 2 * margin - first.line.thickness - last.line.thickness;
    assert!(spare > 0);
    let top = margin
        + match alignment {
            PageAlignment::Top | PageAlignment::Justify => 0,
            PageAlignment::Center => spare / 2,
            PageAlignment::Bottom => spare,
        };
    assert_eq!(first.baseline - first.line.ascent, top);
    let lower = if alignment == PageAlignment::Justify {
        page.height - margin - last.line.thickness
    } else {
        top + first.line.thickness
    };
    assert_eq!(last.baseline - last.line.ascent, lower);
    Ok(())
}

#[test]
fn all_four_vertical_alignment_values_affect_actual_lines_before_and_after_reopening() -> Result<()>
{
    let body = r#"<d:p><d:r><d:t>A</d:t></d:r></d:p><d:p><d:r><d:t>B</d:t></d:r></d:p>
        <d:sectPr><d:vAlign x:k='1' d:val='top'/></d:sectPr>"#;
    for class in [Strict, Transitional] {
        let bytes = fixture(class, body, "", "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        check_alignment(&original, PageAlignment::Top)?;
        let mut previous = original;
        for (value, alignment) in [
            ("center", PageAlignment::Center),
            ("bottom", PageAlignment::Bottom),
            ("both", PageAlignment::Justify),
            ("top", PageAlignment::Top),
        ] {
            let mut props = properties(&previous, 0)?.clone();
            props.section.as_mut().unwrap().vertical_alignment = alignment;
            let first = previous.model().order()[0];
            let edited = doc.edit(previous.version(), |tx| {
                tx.set_paragraph_properties(first, props)
            })?;
            check_alignment(&edited, alignment)?;
            let encoded = session.encode(&edited, SaveTarget::NewFile)?;
            let expected = part(&bytes, MAIN)?.replace("d:val='top'", &format!("d:val='{value}'"));
            assert_eq!(part(&encoded, MAIN)?, expected);
            let (_, reopened) = Package::open(&encoded)?;
            check_alignment(&reopened.snapshot()?, alignment)?;
            previous = edited;
        }
    }
    Ok(())
}

#[test]
fn continuous_paper_changes_and_note_settings_round_trip_at_physical_section_boundaries()
-> Result<()> {
    let body = format!(
        r#"<d:p><d:r><d:t>A</d:t></d:r></d:p>
        <d:p><d:pPr><d:sectPr>
        <d:footnotePr><d:numStart x:k='F' d:val='3'/><d:numRestart d:val="eachSect"/></d:footnotePr>
        <d:pgSz d:w="11906" d:h="16838"/><d:noEndnote/>
        <w15:footnoteColumns xmlns:w15="{W15}" mc:Ignorable="w15" d:val="1"/>
        </d:sectPr></d:pPr><d:r><d:t>B</d:t></d:r></d:p>
        <d:p><d:r><d:t>C</d:t></d:r></d:p><d:p><d:r><d:t>D</d:t></d:r></d:p>
        <d:sectPr><d:type d:val="continuous"/><d:pgSz d:w="16838" d:h="11906" d:orient="landscape"/>
        <d:cols d:num="2" d:space="720" d:sep="1"/></d:sectPr>"#
    );
    let settings = r#"<d:compat><d:noColumnBalance/></d:compat><d:footnotePr><d:pos d:val="beneathText"/><d:numFmt d:val="decimal"/></d:footnotePr>"#;
    for class in [Strict, Transitional] {
        let bytes = fixture(class, &body, settings, "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let ids = original.model().order();
        assert_eq!(ids.len(), 4);
        assert_eq!(original.model().capability(ids[1])?, Capability::Editable);
        let first = section(&original, 0)?;
        assert!(first.notes.suppress_endnotes);
        assert_eq!(first.notes.footnote_columns, Some(1));
        assert_eq!(first.notes.footnotes.start, Some(3));
        assert_eq!(
            first.notes.footnotes.restart,
            Some(NoteRestart::EachSection)
        );
        assert_eq!(
            first
                .notes
                .inherit(original.model().word_settings().notes)
                .footnote_position,
            Some(FootnotePosition::BeneathText)
        );
        assert!(properties(&original, 1)?.section.is_none());
        let second = section(&original, 2)?;
        assert_eq!(second.start, SectionBreak::Continuous);
        assert_eq!(second.page.orientation, Orientation::Landscape);
        assert_eq!(
            second.columns,
            [
                Column {
                    width: 6259,
                    gap_after: 720
                },
                Column {
                    width: 6259,
                    gap_after: 0
                },
            ]
        );
        let before = preview(&original);
        assert_eq!(before.len(), 2);
        assert_eq!(
            (before[0].width, before[1].width),
            (11906 * EMU_PER_TWIP, 16838 * EMU_PER_TWIP)
        );
        assert_eq!(text(&before[0]), "AB");
        assert_eq!(text(&before[1]), "CD");

        let mut a = properties(&original, 0)?.clone();
        let a_section = a.section.as_mut().unwrap();
        a_section.notes.suppress_endnotes = false;
        a_section.notes.footnote_columns = Some(2);
        a_section.notes.footnote_position = Some(FootnotePosition::PageBottom);
        a_section.notes.footnotes.start = Some(7);
        a_section.notes.footnotes.restart = Some(NoteRestart::EachPage);
        a_section.page.width = 12240;
        a_section.page.height = 15840;
        (a_section.page.left, a_section.page.right) = (1440, 1440);
        a_section.columns = vec![
            Column {
                width: 3750,
                gap_after: 510,
            },
            Column {
                width: 5100,
                gap_after: 0,
            },
        ];
        a.references.push(TextReference {
            bytes: 1..1,
            kind: ReferenceKind::Footnote(Note {
                citation: None,
                body: "F".into(),
                format: Default::default(),
            }),
        });
        let mut b = properties(&original, 2)?.clone();
        let b_section = b.section.as_mut().unwrap();
        b_section.page = first.page;
        b_section.columns.clear();
        b_section.separator = false;
        b_section.notes.footnote_columns = Some(1);
        b_section.notes.suppress_endnotes = true;
        b_section.notes.endnote_position = Some(EndnotePosition::SectionEnd);
        b_section.notes.endnotes = NoteNumbering {
            format: Some(NumberFormat::LowerRoman),
            start: Some(4),
            restart: Some(NoteRestart::EachSection),
        };
        b.references.push(TextReference {
            bytes: 1..1,
            kind: ReferenceKind::Endnote(Note {
                citation: None,
                body: "G".into(),
                format: Default::default(),
            }),
        });
        let changed = doc.edit(original.version(), |tx| {
            tx.set_paragraph_properties(ids[0], a.clone())?;
            tx.replace(ids[1], Object::Paragraph("X".into()))?;
            tx.set_paragraph_properties(ids[2], b.clone())
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&saved, "x/1.xml")?, part(&bytes, "x/1.xml")?);
        let xml = part(&saved, MAIN)?;
        assert!(xml.contains("x:k='F' d:val='7'"));
        let tree = roxmltree::Document::parse(&xml).unwrap();
        let w = tree.root_element().tag_name().namespace().unwrap();
        let sections: Vec<_> = tree
            .descendants()
            .filter(|n| n.has_tag_name((w, "sectPr")))
            .collect();
        assert_eq!(sections.len(), 2);
        assert!(
            sections[0]
                .parent_element()
                .unwrap()
                .has_tag_name((w, "pPr"))
        );
        assert!(
            sections[1]
                .parent_element()
                .unwrap()
                .has_tag_name((w, "body"))
        );
        for (node, count, hidden) in [(sections[0], "2", "0"), (sections[1], "1", "1")] {
            let cols = node
                .children()
                .find(|n| n.has_tag_name((W15, "footnoteColumns")))
                .unwrap();
            assert_eq!(cols.attribute((w, "val")), Some(count));
            let flag = node
                .children()
                .find(|n| n.has_tag_name((w, "noEndnote")))
                .unwrap();
            assert_eq!(flag.attribute((w, "val")), Some(hidden));
        }
        let (_, doc) = Package::open(&saved)?;
        let reopened = doc.snapshot()?;
        assert_eq!(properties(&reopened, 0)?, &a);
        assert_eq!(properties(&reopened, 2)?, &b);
        assert_eq!(
            reopened.model().capability(reopened.model().order()[1])?,
            Capability::Editable
        );
        let output = preview(&reopened);
        assert_eq!(output.len(), 2);
        assert_eq!(output[0].width, 12240 * EMU_PER_TWIP);
        assert_eq!(output[1].height, 16838 * EMU_PER_TWIP);
        assert_eq!(text(&output[0]), "A7X7 F");
        assert_eq!(text(&output[1]), "CivDiv G");
    }
    Ok(())
}

#[test]
fn an_unrelated_extension_named_like_the_column_setting_stays_protected() -> Result<()> {
    for class in [Strict, Transitional] {
        for xml in [
            r#"<d:sectPr><x:footnoteColumns d:val="1"/></d:sectPr>"#.to_owned(),
            format!(r#"<w15:footnoteColumns xmlns:w15="{W15}" d:val="1"/>"#),
            format!(
                r#"<d:sectPr><w15:footnoteColumns xmlns:w15="{W15}" d:val="1"><x:p/></w15:footnoteColumns></d:sectPr>"#
            ),
        ] {
            let body = format!("<d:p><d:pPr>{xml}</d:pPr><d:r><d:t>A</d:t></d:r></d:p>");
            let bytes = fixture(class, &body, "", "")?;
            let (_, doc) = Package::open(&bytes)?;
            let original = doc.snapshot()?;
            assert_eq!(
                original.model().capability(original.model().order()[0])?,
                Capability::Preserve
            );
        }
    }
    Ok(())
}

/// Word 16.0.20625 gives each missing value on its own: section properties, then the page width and
/// height and the margins at the left, right, top and bottom.
const UNNAMED: &[(&str, [i32; 6])] = &[
    ("", [12240, 15840, 1800, 1800, 1440, 1440]),
    ("<d:sectPr/>", [12240, 15840, 1800, 1800, 1440, 1440]),
    (
        r#"<d:sectPr><d:pgSz d:w="11906" d:h="16838"/></d:sectPr>"#,
        [11906, 16838, 1800, 1800, 1440, 1440],
    ),
    (
        r#"<d:sectPr><d:pgMar d:left="1000"/></d:sectPr>"#,
        [12240, 15840, 1000, 1800, 1440, 1440],
    ),
    (
        r#"<d:sectPr><d:pgMar d:top="1000" d:bottom="1000"/></d:sectPr>"#,
        [12240, 15840, 1800, 1800, 1000, 1000],
    ),
];

fn sizes(section: &Section) -> [i32; 6] {
    let page = section.page;
    let wide = |value: u32| i32::try_from(value).unwrap();
    [
        wide(page.width),
        wide(page.height),
        wide(page.left),
        wide(page.right),
        page.top,
        page.bottom,
    ]
}

#[test]
fn a_file_that_names_no_page_gets_the_one_word_takes() -> Result<()> {
    let text = |text: &str| format!("<d:p><d:r><d:t>{text}</d:t></d:r></d:p>");
    let margin = |page: &OutputPage| page.lines[0].x / EMU_PER_TWIP;
    for class in [Strict, Transitional] {
        for (properties, expected) in UNNAMED {
            let body = [&text("A"), &text("B"), *properties].concat();
            let bytes = fixture(class, &body, "", "")?;
            let (package, doc) = Package::open(&bytes)?;
            let start = doc.snapshot()?;
            assert_eq!(sizes(section(&start, 0)?), *expected, "{properties}");
            assert_eq!(margin(&preview(&start)[0]), i64::from(expected[2]));
            // An edit of the text writes nothing about the page.
            let ids = start.model().order().to_vec();
            let typed = doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(ids[1]), &[(0..1, "C")])?;
                tx.split_paragraph(ids[0], 1).map(drop)
            })?;
            let saved = part(&package.encode(&typed)?, MAIN)?;
            assert_eq!(
                saved.matches("sectPr").count(),
                body.matches("sectPr").count()
            );
            assert!(saved.contains(*properties), "{saved}");
            // Another margin is written together with the values that stay.
            let moved = doc.edit(typed.version(), |tx| {
                let mut props = tx.model().paragraph_properties(ids[0])?.clone();
                let section = props.section.as_mut();
                section
                    .ok_or(eoc_model::ModelError::InvalidLocation)?
                    .page
                    .left = 2000;
                tx.set_paragraph_properties(ids[0], props)
            })?;
            let (_, again) = Package::open(&package.encode(&moved)?)?;
            let mut expected = *expected;
            expected[2] = 2000;
            assert_eq!(
                sizes(section(&again.snapshot()?, 0)?),
                expected,
                "{properties}"
            );
        }
        // The text behind the last section properties has a page of its own.
        let inner =
            r#"<d:p><d:pPr><d:sectPr><d:pgSz d:w="9000" d:h="9000"/></d:sectPr></d:pPr></d:p>"#;
        let bytes = fixture(class, &[inner, &text("A")].concat(), "", "")?;
        let (_, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        assert_eq!(
            sizes(section(&start, 0)?),
            [9000, 9000, 1800, 1800, 1440, 1440]
        );
        assert_eq!(sizes(section(&start, 1)?), UNNAMED[0].1);
    }
    Ok(())
}

#[test]
fn a_new_document_names_its_page() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let shown = [11906, 16838, 1440, 1440, 1440, 1440];
        assert_eq!(sizes(section(&start, 0)?), shown);
        // Without a section the model shows the same page.
        let plain = doc.edit(start.version(), |tx| {
            let first = tx.model().order()[0];
            let mut props = tx.model().paragraph_properties(first)?.clone();
            props.section = None;
            tx.set_paragraph_properties(first, props)
        })?;
        let (_, again) = Package::open(&package.encode(&plain)?)?;
        assert_eq!(sizes(section(&again.snapshot()?, 0)?), shown);
    }
    Ok(())
}
