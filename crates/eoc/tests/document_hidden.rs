use std::io::{Cursor, Write};
use std::ops::Range;

use eoc::model::{
    Cell, CellAddress, CellLayout, CharacterStyle, EditTarget, Format, Model, ModelError,
    NamedStyle, Object, ObjectId, ParagraphProperties, ReviewDecision, RevisionKind, Style,
    StyleKind, Table, TableLayout, TextFormat, WordSettings,
};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use eoc_io::{Error, Package, Result};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const WORD: [FileFormat; 2] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
];
const ODT: [FileFormat; 4] = [
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];
const MAIN: &str = "word/document.xml";
const CONTENT: &str = "content.xml";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";

fn hidden(value: bool) -> Format {
    Format {
        hidden: Some(value),
        ..Format::default()
    }
}

fn span(bytes: Range<usize>, value: bool) -> TextFormat {
    TextFormat {
        bytes,
        format: hidden(value),
    }
}

fn visibility(model: &Model, id: ObjectId) -> Result<Vec<Option<bool>>> {
    let target = EditTarget::Object(id);
    let ranges = model.layout_formats(target)?;
    Ok(target
        .text(model)?
        .char_indices()
        .map(|(at, _)| {
            ranges
                .iter()
                .find(|r| r.bytes.contains(&at))
                .and_then(|r| r.format.hidden)
        })
        .collect())
}

fn part<'a>(package: &'a Package, name: &str) -> Result<&'a str> {
    std::str::from_utf8(package.part(name)?).map_err(|_| Error::InvalidXml)
}

fn replace_part(input: &[u8], path: &str, value: &str) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(input))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut replaced = false;
    for i in 0..source.len() {
        let file = source.by_index(i)?;
        if file.name()? == path {
            out.start_file(
                path,
                SimpleFileOptions::default().compression_method(file.compression()),
            )?;
            out.write_all(value.as_bytes())?;
            replaced = true;
        } else {
            out.raw_copy_file(file)?;
        }
    }
    assert!(replaced);
    Ok(out.finish()?.into_inner())
}

#[test]
fn explicit_show_hide_and_clear_round_trip_with_the_complete_source_text() -> Result<()> {
    for format in WORD.into_iter().chain(ODT) {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let p = blank.model().order()[0];
        let initial = doc.edit(blank.version(), |tx| {
            tx.replace(p, Object::Paragraph("A中BC".into()))?;
            tx.set_text_format(p, 0..5, hidden(true))?;
            tx.set_text_format(p, 1..4, hidden(false))?;
            tx.set_text_format(
                p,
                1..4,
                Format {
                    bold: Some(true),
                    ..Format::default()
                },
            )
        })?;
        assert_eq!(
            visibility(initial.model(), p)?,
            [Some(true), Some(false), Some(true), None]
        );
        let bytes = session.encode(&initial, SaveTarget::NewFile)?;
        let mut reopened = Session::default();
        let key = reopened.open_bytes(&bytes)?;
        assert_eq!(reopened.input(key)?, Input::Document(format));
        let word = matches!(format, FileFormat::Docx(_));
        let xml = std::str::from_utf8(reopened.part(key, if word { MAIN } else { CONTENT })?)
            .map_err(|_| Error::InvalidXml)?;
        let tree = roxmltree::Document::parse(xml).map_err(|_| Error::InvalidXml)?;
        if word {
            let w = tree.root_element().tag_name().namespace().unwrap();
            let values: Vec<_> = tree
                .descendants()
                .filter(|n| n.has_tag_name((w, "vanish")))
                .map(|n| n.attribute((w, "val")))
                .collect();
            assert_eq!(values, [Some("1"), Some("0"), Some("1")]);
        } else {
            let values: Vec<_> = tree
                .descendants()
                .filter(|n| n.has_tag_name((STYLE, "text-properties")))
                .filter_map(|n| n.attribute((TEXT, "display")))
                .collect();
            assert_eq!(values, ["none", "true"]);
        }
        let copy = reopened.document(key)?;
        let loaded = copy.snapshot()?;
        let id = loaded.model().order()[0];
        assert_eq!(loaded.model().object(id)?, initial.model().object(p)?);
        assert_eq!(
            loaded.model().text_formats(id)?,
            initial.model().text_formats(p)?
        );
        let edited = copy.edit(loaded.version(), |tx| {
            tx.set_text_format(id, 0..1, Format::default())?;
            tx.set_text_format(id, 1..4, hidden(true))?;
            tx.replace_utf8(EditTarget::Object(id), &[(1..4, "形式")])
        })?;
        let output = reopened.encode(&edited, SaveTarget::NewFile)?;
        let (_, doc) = Package::open(&output)?;
        let after = doc.snapshot()?;
        let current = after.model().order()[0];
        assert_eq!(EditTarget::Object(current).text(after.model())?, "A形式BC");
        assert_eq!(
            after.model().text_formats(current)?,
            [
                TextFormat {
                    bytes: 1..7,
                    format: Format {
                        bold: Some(true),
                        ..hidden(true)
                    },
                },
                span(7..8, true),
            ]
        );
        let undo = copy.undo(edited.version())?;
        assert_eq!(undo.content_id(), loaded.content_id());
        assert_eq!(
            visibility(undo.model(), id)?,
            [Some(true), Some(false), Some(true), None]
        );
        assert_eq!(copy.redo(undo.version())?.content_id(), edited.content_id());
    }
    Ok(())
}

#[test]
fn named_paragraph_and_character_styles_distinguish_word_toggles_from_odf_overrides() -> Result<()>
{
    for format in WORD.into_iter().chain(ODT) {
        let word = matches!(format, FileFormat::Docx(_));
        let (package, doc) = Package::create(format)?;
        let blank = doc.snapshot()?;
        let p = blank.model().order()[0];
        let styled = doc.edit(blank.version(), |tx| {
            let parent = tx.insert_named_style(
                NamedStyle::new("P1", StyleKind::Paragraph),
                Style {
                    parent: None,
                    format: hidden(true),
                },
            )?;
            let child = tx.insert_named_style(
                NamedStyle::new("P2", StyleKind::Paragraph),
                Style {
                    parent: Some(parent),
                    ..Style::default()
                },
            )?;
            let character = tx.insert_named_style(
                NamedStyle::new("T1", StyleKind::Character),
                Style {
                    parent: None,
                    format: hidden(true),
                },
            )?;
            tx.replace(p, Object::Paragraph("1234".into()))?;
            tx.set_style(p, Some(child))?;
            tx.set_paragraph_properties(
                p,
                ParagraphProperties {
                    characters: vec![CharacterStyle {
                        bytes: 1..3,
                        style: character,
                    }],
                    ..ParagraphProperties::default()
                },
            )?;
            tx.set_text_format(p, 2..4, hidden(false))
        })?;
        let expected = [Some(true), Some(!word), Some(false), Some(false)];
        assert_eq!(visibility(styled.model(), p)?, expected);
        let (opened, copy) = Package::open(&package.encode(&styled)?)?;
        let read = copy.snapshot()?;
        let model = read.model();
        let id = model.order()[0];
        let base = model.style_by_key("P1").unwrap();
        let child = model.style_by_key("P2").unwrap();
        assert_eq!(model.object_style(id)?, Some(child));
        assert_eq!(model.style(child)?.format.hidden, None);
        assert_eq!(model.resolve_style(child)?.hidden, Some(true));
        assert_eq!(model.text_formats(id)?, [span(2..4, false)]);
        assert_eq!(visibility(model, id)?, expected);
        let shown = copy.edit(read.version(), |tx| {
            tx.update_style(
                base,
                Style {
                    parent: None,
                    format: hidden(false),
                },
            )
        })?;
        assert!(shown.changes().invalidated.contains(&id));
        let (_, again) = Package::open(&opened.encode(&shown)?)?;
        let state = again.snapshot()?;
        let after = state.model();
        let id = after.order()[0];
        assert_eq!(
            after
                .resolve_style(after.object_style(id)?.unwrap())?
                .hidden,
            Some(false)
        );
        assert_eq!(
            visibility(after, id)?,
            [Some(false), Some(true), Some(false), Some(false)]
        );
        assert_eq!(visibility(model, model.order()[0])?, expected);
    }
    Ok(())
}

#[test]
fn alternate_direct_runs_use_the_current_source_fonts_and_style_hierarchy() -> Result<()> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        default_format: hidden(true),
        ..WordSettings::default()
    })?;
    let p = model.insert(Object::Paragraph("A中e\u{301}B".into()))?;
    let paragraph = model.insert_named_style(
        NamedStyle::new("P", StyleKind::Paragraph),
        Style {
            parent: None,
            format: hidden(false),
        },
    )?;
    let character = model.insert_named_style(
        NamedStyle::new("C", StyleKind::Character),
        Style {
            parent: None,
            format: hidden(false),
        },
    )?;
    model.set_style(p, Some(paragraph))?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            characters: vec![CharacterStyle {
                bytes: 1..4,
                style: character,
            }],
            ..ParagraphProperties::default()
        },
    )?;
    model.record_font(p, 0..8, "EOC-Hans")?;
    let stored = Format {
        font_family: Some("EOC-Latn".into()),
        ..hidden(false)
    };
    model.set_text_format(p, 0..4, stored.clone())?;
    let current = model.layout_formats(EditTarget::Object(p))?;
    assert_eq!(current[0].bytes, 0..4);
    assert_eq!(current[0].format, stored);
    assert_eq!(
        model.layout_formats_with_direct(p, model.text_formats(p)?)?,
        current
    );
    let inherited = model.layout_formats_with_direct(p, &[])?;
    let source = |bytes, value| TextFormat {
        bytes,
        format: Format {
            font_family: Some("EOC-Hans".into()),
            ..hidden(value)
        },
    };
    assert_eq!(
        inherited,
        [source(0..1, false), source(1..4, true), source(4..8, false)]
    );
    let alternate = [span(1..4, false), span(4..5, true), span(5..7, false)];
    let projected = model.layout_formats_with_direct(p, &alternate)?;
    assert_eq!(
        projected,
        [source(0..4, false), source(4..7, true), source(7..8, false)]
    );
    for bad in [
        vec![span(0..0, true)],
        vec![span(1..2, false)],
        vec![span(7..usize::MAX, true)],
        vec![span(1..4, true), span(0..1, false)],
        vec![span(0..4, false), span(1..4, true)],
        vec![TextFormat {
            bytes: 0..1,
            format: Format {
                font_family: Some(" ".into()),
                ..hidden(true)
            },
        }],
    ] {
        assert_eq!(
            model.layout_formats_with_direct(p, &bad),
            Err(ModelError::InvalidLocation)
        );
    }
    assert_eq!(model.layout_formats(EditTarget::Object(p))?, current);
    assert_eq!(
        model.text_formats(p)?,
        [TextFormat {
            bytes: 0..4,
            format: stored
        }]
    );
    Ok(())
}

#[test]
fn word_vanish_handles_native_boolean_forms_and_keeps_unrelated_markup() -> Result<()> {
    let body = r#"<w:p xmlns:x="urn:x"><w:pPr><w:rPr><w:vanish/><w:lang w:val="en-US"/></w:rPr></w:pPr>
        <w:r><w:rPr><w:vanish x:k='1'/><w:webHidden/></w:rPr><w:t>A</w:t></w:r>
        <w:r><w:rPr><w:vanish w:val="false"/></w:rPr><w:t>B</w:t></w:r>
        <w:r><w:rPr><w:webHidden/><w:specVanish/></w:rPr><w:t>C</w:t></w:r>
        </w:p>"#;
    for format in WORD {
        let (package, doc) = Package::create(format)?;
        let blank = package.encode(&doc.snapshot()?)?;
        let main = part(&package, MAIN)?.replace("<w:p/>", body);
        let source = replace_part(&blank, MAIN, &main)?;
        let (file, current) = Package::open(&source)?;
        let start = current.snapshot()?;
        let id = start.model().order()[0];
        assert_eq!(
            visibility(start.model(), id)?,
            [Some(true), Some(false), None]
        );
        let mut props = start.model().paragraph_properties(id)?.clone();
        assert_eq!(props.mark.hidden, Some(true));
        props.mark.hidden = Some(false);
        let changed = current.edit(start.version(), |tx| {
            tx.set_paragraph_properties(id, props)?;
            tx.set_text_format(id, 0..1, hidden(false))
        })?;
        let (saved, copy) = Package::open(&file.encode(&changed)?)?;
        let xml = part(&saved, MAIN)?;
        for preserved in [
            "x:k='1'",
            "<w:webHidden/><w:specVanish/>",
            r#"<w:lang w:val="en-US"/>"#,
            r#"<w:vanish w:val="false"/>"#,
        ] {
            assert!(xml.contains(preserved));
        }
        let loaded = copy.snapshot()?;
        let id = loaded.model().order()[0];
        assert_eq!(
            loaded.model().paragraph_properties(id)?.mark.hidden,
            Some(false)
        );
        assert_eq!(loaded.model().text_formats(id)?, [span(0..2, false)]);
        let clear = copy.edit(loaded.version(), |tx| {
            tx.set_text_format(id, 0..1, Format::default())
        })?;
        assert_eq!(saved.encode(&clear), Err(Error::Unrepresentable));
        assert_eq!(part(&saved, MAIN)?, xml);
        let undo = copy.undo(clear.version())?;
        assert_eq!(undo.content_id(), loaded.content_id());
        for invalid in [r#"<w:vanish w:val="2"/>"#, "<w:vanish/><w:vanish/>"] {
            let broken = main.replace("<w:vanish x:k='1'/>", invalid);
            assert!(matches!(
                Package::open(&replace_part(&blank, MAIN, &broken)?),
                Err(Error::InvalidPackage)
            ));
        }
    }
    Ok(())
}

#[test]
fn tracked_word_visibility_round_trips_previous_and_current_declarations() -> Result<()> {
    for format in WORD {
        let (file, doc) = Package::create(format)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let original = doc.edit(blank.version(), |tx| {
            tx.replace(id, Object::Paragraph("A中B".into()))?;
            tx.set_text_format(id, 1..4, hidden(true))
        })?;
        let changed = doc.track_format(
            original.version(),
            id,
            1..4,
            hidden(false),
            "u1",
            Some(1_700_000_000_123),
        )?;
        let (saved, opened) = Package::open(&file.encode(&changed)?)?;
        let state = opened.snapshot()?;
        let id = state.model().order()[0];
        let [revision] = state.model().revisions(id)? else {
            panic!()
        };
        assert_eq!(revision.bytes, 1..4);
        assert_eq!(
            revision.kind,
            RevisionKind::formatting(vec![span(0..3, true)])
        );
        assert_eq!(state.model().text_formats(id)?, [span(1..4, false)]);
        for (decision, prior) in [
            (ReviewDecision::Accept, false),
            (ReviewDecision::Reject, true),
        ] {
            let base = opened.snapshot()?;
            let result = opened.review(base.version(), Some(revision.id), decision)?;
            let (package, copy) = Package::open(&saved.encode(&result)?)?;
            assert!(!part(&package, MAIN)?.contains("rPrChange"));
            let read = copy.snapshot()?;
            let current = read.model().order()[0];
            assert!(read.model().revisions(current)?.is_empty());
            assert_eq!(read.model().text_formats(current)?, [span(1..4, prior)]);
            assert_eq!(read.model().object(current)?, state.model().object(id)?);
            assert_eq!(
                opened.undo(result.version())?.content_id(),
                state.content_id()
            );
        }
    }
    Ok(())
}

#[test]
fn word_table_cells_keep_opposite_visibility_at_the_same_row() -> Result<()> {
    for format in WORD {
        let mut table = Table::new(1, 2)?;
        let mut layout = TableLayout {
            widths: vec![720, 720],
            ..TableLayout::default()
        };
        for column in 0..2 {
            table.set(
                0,
                column,
                Cell {
                    text: column.to_string(),
                    ..Cell::default()
                },
            )?;
            layout.cells.insert(
                (0, column),
                CellLayout {
                    format: hidden(column == 0),
                    ..CellLayout::default()
                },
            );
        }
        table.set_document_layout(layout)?;
        let (file, doc) = Package::create(format)?;
        let state = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(Object::Table(table)).map(drop)
        })?;
        let (_, opened) = Package::open(&file.encode(&state)?)?;
        let copy = opened.snapshot()?;
        let id = copy.model().order()[1];
        for column in 0..2 {
            let cell = CellAddress {
                table: id,
                row: 0,
                column,
            };
            let target = match copy.model().story(cell)? {
                [] => EditTarget::Cell(cell),
                [line] => EditTarget::Object(*line),
                _ => panic!("{format:?}"),
            };
            assert_eq!(target.text(copy.model())?, column.to_string());
            // The rest is what a new document states for all its text.
            let model = copy.model();
            let family = (model.default_fonts()).and_then(|fonts| fonts.family('0', None));
            assert_eq!(
                copy.model().layout_formats(target)?,
                [TextFormat {
                    bytes: 0..1,
                    format: Format {
                        hidden: Some(column == 0),
                        font_family: family.map(str::to_owned),
                        ..copy.model().default_format().clone()
                    },
                }]
            );
        }
        assert_eq!(
            copy.model().layout_formats_with_direct(id, &[]),
            Err(ModelError::InvalidLocation)
        );
    }
    Ok(())
}

#[test]
fn odf_condition_and_shared_automatic_styles_survive_a_local_clear() -> Result<()> {
    let shared = r#"<s:style s:name="T" s:family="text"><s:text-properties t:display="condition" t:condition="none" s:text-blinking="true"/></s:style>"#;
    let other = r#"<text:p><text:span text:style-name='T'>&#66;</text:span></text:p>"#;
    let styles = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:t="{TEXT}">{shared}</office:automatic-styles>"#
    );
    let body = format!(r#"<text:p><text:span text:style-name="T">A</text:span></text:p>{other}"#);
    for format in ODT {
        let (blank, empty) = Package::create(format)?;
        let xml = part(&blank, CONTENT)?
            .replace("<text:p/>", &body)
            .replace("<office:body>", &format!("{styles}<office:body>"));
        let bytes = replace_part(&blank.encode(&empty.snapshot()?)?, CONTENT, &xml)?;
        let (file, doc) = Package::open(&bytes)?;
        let read = doc.snapshot()?;
        let &[first, second] = read.model().order() else {
            panic!()
        };
        for id in [first, second] {
            assert_eq!(read.model().text_formats(id)?, [span(0..1, true)]);
        }
        let cleared = doc.edit(read.version(), |tx| {
            tx.set_text_format(first, 0..1, Format::default())
        })?;
        let (saved, reopened) = Package::open(&file.encode(&cleared)?)?;
        let text = part(&saved, CONTENT)?;
        assert!(text.contains(shared) && text.contains(other));
        assert_eq!(text.matches(r#"s:text-blinking="true""#).count(), 2);
        assert_eq!(text.matches(r#"t:condition="none""#).count(), 1);
        let after = reopened.snapshot()?;
        let &[a, b] = after.model().order() else {
            panic!()
        };
        assert_eq!(visibility(after.model(), a)?, [None]);
        assert_eq!(visibility(after.model(), b)?, [Some(true)]);
        assert_eq!(EditTarget::Object(a).text(after.model())?, "A");
        assert_eq!(EditTarget::Object(b).text(after.model())?, "B");
    }
    Ok(())
}

#[test]
fn deleted_hidden_text_remains_recoverable_after_native_and_cross_format_saves() -> Result<()> {
    for format in WORD.into_iter().chain(ODT) {
        let (file, doc) = Package::create(format)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        let start = doc.edit(base.version(), |tx| {
            tx.replace(p, Object::Paragraph("1形式2".into()))?;
            tx.set_text_format(p, 1..7, hidden(true))
        })?;
        let deleted = doc.track_text(start.version(), p, 1..7, "", "EOC", Some(1234))?;
        let other = if matches!(format, FileFormat::Docx(_)) {
            ODT[2]
        } else {
            WORD[0]
        };
        for bytes in [
            file.encode(&deleted)?,
            file.plan_conversion(&deleted, other)?.encode()?,
        ] {
            let (copy, reopened) = Package::open(&bytes)?;
            let loaded = reopened.snapshot()?;
            let id = loaded.model().order()[0];
            assert_eq!(EditTarget::Object(id).text(loaded.model())?, "12");
            let [revision] = loaded.model().revisions(id)? else {
                panic!()
            };
            assert_eq!(revision.bytes, 1..1);
            assert_eq!(
                revision.kind,
                RevisionKind::Deletion {
                    text: "形式".into(),
                    formats: vec![span(0..6, true)],
                }
            );
            let restored = reopened.review(loaded.version(), None, ReviewDecision::Reject)?;
            let (_, clean) = Package::open(&copy.encode(&restored)?)?;
            let state = clean.snapshot()?;
            let key = state.model().order()[0];
            assert_eq!(state.model().object(key)?, start.model().object(p)?);
            assert_eq!(state.model().text_formats(key)?, [span(1..7, true)]);
            assert!(state.model().revisions(key)?.is_empty());
        }
        assert_eq!(doc.snapshot()?.version(), deleted.version());
    }
    Ok(())
}

#[test]
fn editing_a_native_named_style_preserves_the_sheet_defaults_and_unrelated_attributes() -> Result<()>
{
    for format in WORD.into_iter().chain(ODT) {
        let word = matches!(format, FileFormat::Docx(_));
        let (blank, doc) = Package::create(format)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        let first = doc.edit(base.version(), |tx| {
            let style = tx.insert_named_style(
                NamedStyle::new("P", StyleKind::Paragraph),
                Style {
                    parent: None,
                    format: hidden(true),
                },
            )?;
            tx.replace(p, Object::Paragraph("1".into()))?;
            tx.set_style(p, Some(style))?;
            tx.insert(Object::Paragraph("2".into())).map(drop)
        })?;
        let bytes = blank.encode(&first)?;
        let (seed, _) = Package::open(&bytes)?;
        let path = seed
            .parts()
            .find(|item| {
                item.name == "styles.xml"
                    || item.name.ends_with(".xml")
                        && part(&seed, item.name).is_ok_and(|xml| xml.starts_with("<w:styles "))
            })
            .ok_or(Error::InvalidPackage)?
            .name;
        let defaults = r#"<w:vanish/><w:sz w:val="24"/>"#;
        let sheet = part(&seed, path)?;
        let modified = if word {
            sheet
                .replace(
                    r#"<w:vanish w:val="1"/>"#,
                    r#"<w:vanish xmlns:x="urn:x" w:val="0" x:k='1'/>"#,
                )
                .replace(r#"<w:sz w:val="24"/>"#, defaults)
        } else {
            sheet.replace(
                r#"text:display="none""#,
                r#"text:display="condition" text:condition="none" style:text-blinking="true""#,
            )
        };
        let (source, editor) = Package::open(&replace_part(&bytes, path, &modified)?)?;
        let input = editor.snapshot()?;
        let &[one, two] = input.model().order() else {
            panic!()
        };
        let parent = input.model().object_style(one)?.unwrap();
        assert_eq!(input.model().style(parent)?.format.hidden, Some(!word));
        let default = word.then_some(true);
        assert_eq!(input.model().word_settings().default_format.hidden, default);
        assert_eq!(visibility(input.model(), one)?, [Some(!word)]);
        assert_eq!(visibility(input.model(), two)?, [default]);
        let changed = editor.edit(input.version(), |tx| {
            tx.update_style(
                parent,
                Style {
                    parent: None,
                    format: hidden(word),
                },
            )
        })?;
        let (saved, reopened) = Package::open(&source.encode(&changed)?)?;
        let written = part(&saved, path)?;
        if word {
            assert!(written.contains(defaults) && written.contains("x:k='1'"));
        } else {
            assert!(written.contains(r#"style:text-blinking="true""#));
            assert!(written.contains(r#"text:display="true""#));
            assert!(!written.contains("text:condition="));
        }
        let output = reopened.snapshot()?;
        let &[a, b] = output.model().order() else {
            panic!()
        };
        assert_eq!(visibility(output.model(), a)?, [Some(word)]);
        assert_eq!(visibility(output.model(), b)?, [default]);
    }
    Ok(())
}
