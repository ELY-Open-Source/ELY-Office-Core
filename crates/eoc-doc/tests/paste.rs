use std::sync::Arc;

use eoc_doc::{BodyPaste, list_labels, paste_body, paste_paragraphs};
use eoc_model::{
    Alignment, Break, Cell, CellAddress, CellRange, CharacterStyle, Chart, ChartKind, Clip,
    ClipContent, ClipPart, Comment, CommentReply, CommentTarget, CommentThread, ContentControl,
    Crop, DiagnosticKind, Document, Drawing, EditTarget, Equation, Format, ListLevel, ListSuffix,
    Location, Marker, Model, ModelError, NamedStyle, Note, NumberFormat, Numbering, Object,
    ObjectId, ParagraphFlow, ParagraphFormat, ParagraphProperties, Picture, PictureData,
    ReferenceKind, Script, Section, Series, Shape, Snapshot, Style, StyleId, StyleKind, Table,
    TextFormat, TextReference, Theme, ThemeColor, ThemeFont,
};

type Result<T> = std::result::Result<T, ModelError>;

fn paragraph(model: &mut Model, text: &str, style: Option<StyleId>) -> Result<ObjectId> {
    let id = model.insert(Object::Paragraph(text.into()))?;
    model.set_style(id, style)?;
    Ok(id)
}

fn style(model: &Model, key: &str) -> StyleId {
    model.style_by_key(key).unwrap()
}

fn named<'a>(model: &'a Model, key: &str) -> Result<&'a NamedStyle> {
    model
        .named_style(style(model, key))?
        .ok_or(ModelError::InvalidLocation)
}

fn define(
    model: &mut Model,
    key: &str,
    name: &str,
    parent: Option<StyleId>,
    format: Format,
) -> Result<StyleId> {
    let mut meta = NamedStyle::new(key, StyleKind::Paragraph);
    meta.name = name.to_owned();
    model.insert_named_style(meta, Style { parent, format })
}

fn character(model: &mut Model) -> Result<StyleId> {
    let parent = model.insert_named_style(
        NamedStyle::new("R0", StyleKind::Character),
        Style {
            format: Format {
                italic: Some(true),
                ..Format::default()
            },
            parent: None,
        },
    )?;
    model.insert_named_style(
        NamedStyle::new("R1", StyleKind::Character),
        Style {
            parent: Some(parent),
            format: Format {
                script: Some(Script::Superscript),
                ..Format::default()
            },
        },
    )
}

#[test]
fn mapped_parent_character_spans_and_conflicting_display_names_survive_history() -> Result<()> {
    let mut source = Model::default();
    let parent = define(
        &mut source,
        "P",
        "A",
        None,
        Format {
            bold: Some(true),
            ..Format::default()
        },
    )?;
    let child = define(&mut source, "C", "B", Some(parent), Format::default())?;
    let reserved = define(&mut source, "P_2", "A_2", None, Format::default())?;
    let span = character(&mut source)?;
    let p = paragraph(&mut source, "中1\n2", Some(child))?;
    let q = paragraph(&mut source, "3", Some(reserved))?;
    source.set_paragraph_format(
        p,
        ParagraphFormat {
            alignment: Some(Alignment::End),
            ..ParagraphFormat::default()
        },
    )?;
    source.set_paragraph_properties(
        p,
        ParagraphProperties {
            mark: Default::default(),
            characters: vec![
                CharacterStyle {
                    bytes: 0..3,
                    style: span,
                },
                CharacterStyle {
                    bytes: 5..6,
                    style: span,
                },
            ],
            controls: vec![ContentControl {
                tag: "T1".into(),
                alias: Some("X".into()),
                bytes: 0..4,
                lock_content: false,
                lock_control: false,
            }],
            section: Some(Box::new(Section {
                number_start: Some(4),
                ..Section::default()
            })),
            breaks: vec![(4, Break::Column)],
            references: Vec::new(),
            continues_contents: false,
            flow: ParagraphFlow {
                keep_next: Some(true),
                ..ParagraphFlow::default()
            },
        },
    )?;
    source.set_text_format(
        p,
        3..4,
        Format {
            color_rgb: Some([2, 3, 4]),
            ..Format::default()
        },
    )?;
    let from = Document::new(source)?.snapshot()?;
    let mut target = Model::default();
    let old_parent = define(
        &mut target,
        "P",
        "A",
        None,
        Format {
            bold: Some(false),
            ..Format::default()
        },
    )?;
    let old_child = define(&mut target, "C", "B", Some(old_parent), Format::default())?;
    let old_character = character(&mut target)?;
    let left = paragraph(&mut target, "4", Some(old_child))?;
    let right = paragraph(&mut target, "5", None)?;
    let document = Document::new(target)?;
    let base = document.snapshot()?;
    let changed = paste_paragraphs(&document, base.version(), 1, &from, &[p, q])?;
    let model = changed.model();
    assert_eq!(model.order().len(), 4);
    assert_eq!((model.order()[0], model.order()[3]), (left, right));
    let a = model.order()[1];
    let b = model.order()[2];
    assert_ne!(a, p);
    assert_eq!(model.object(a)?, from.model().object(p)?);
    assert_eq!(model.object_style(left)?, Some(old_child));
    assert_eq!(model.style(old_child)?.parent, Some(old_parent));
    assert_eq!(model.resolve_style(old_child)?.bold, Some(false));
    assert_eq!(model.object_style(a)?, Some(style(model, "C_2")));
    assert_eq!(model.object_style(b)?, Some(style(model, "P_2")));
    assert_eq!(
        model.style(style(model, "C_2"))?.parent,
        Some(style(model, "P_3"))
    );
    assert_eq!(model.resolve_style(style(model, "C_2"))?.bold, Some(true));
    assert_eq!(named(model, "P_2")?.name, "A_2");
    assert_eq!(named(model, "P_3")?.name, "A_3");
    assert_eq!(named(model, "C_2")?.name, "B_2");
    assert_eq!(
        model.paragraph_format(a)?,
        from.model().paragraph_format(p)?
    );
    assert_eq!(model.text_formats(a)?, from.model().text_formats(p)?);
    let mut expected = from.model().paragraph_properties(p)?.clone();
    for range in &mut expected.characters {
        range.style = old_character;
    }
    assert_eq!(model.paragraph_properties(a)?, &expected);
    assert_eq!(model.style_ids().count(), 7);
    let reverted = document.undo(changed.version())?;
    assert_eq!(reverted.model().order(), [left, right]);
    assert_eq!(reverted.model().style_ids().count(), 4);
    assert_eq!(reverted.content_id(), base.content_id());
    let restored = document.redo(reverted.version())?;
    assert_eq!(restored.model().order(), model.order());
    assert_eq!(restored.model().paragraph_properties(a)?, &expected);
    let again = paste_paragraphs(&document, restored.version(), 4, &from, &[p, q])?;
    assert_eq!(again.model().style_ids().count(), 7);
    assert_eq!(
        again.model().object_style(again.model().order()[4])?,
        model.object_style(a)?
    );
    assert_eq!(from.model().order(), [p, q]);
    assert_eq!(
        from.model().paragraph_properties(p)?.characters[0].style,
        span
    );
    Ok(())
}

#[test]
fn identical_anonymous_ancestors_and_named_definitions_use_target_ids() -> Result<()> {
    fn populate() -> Result<(Model, StyleId, StyleId)> {
        let mut model = Model::default();
        let parent = model.insert_style(Style::default())?;
        let anon = model.insert_style(Style {
            parent: Some(parent),
            format: Format {
                font_family: Some("F1".into()),
                ..Format::default()
            },
        })?;
        let root = define(&mut model, "A", "A", None, Format::default())?;
        let named = define(&mut model, "B", "B", Some(root), Format::default())?;
        Ok((model, anon, named))
    }
    let (mut src, anon, named) = populate()?;
    let a = paragraph(&mut src, "A", Some(anon))?;
    let b = paragraph(&mut src, "B", Some(named))?;
    let from = Document::new(src)?.snapshot()?;
    let (dest, other, existing) = populate()?;
    let doc = Document::new(dest)?;
    let done = paste_paragraphs(&doc, doc.snapshot()?.version(), 0, &from, &[a, b, a])?;
    let model = done.model();
    assert_eq!(model.style_ids().count(), 4);
    for (&key, expected) in model.order().iter().zip([other, existing, other]) {
        assert_eq!(model.object_style(key)?, Some(expected));
    }
    assert_ne!(model.order()[0], model.order()[2]);
    Ok(())
}

fn original_theme() -> Theme {
    Theme {
        major: "F1".into(),
        minor: "F2".into(),
        colors: [
            (ThemeColor::Accent1, [1, 2, 3]),
            (ThemeColor::Accent2, [4, 5, 6]),
        ]
        .into(),
    }
}

#[test]
fn independently_preserve_compatible_font_and_color_slots_in_both_style_kinds() -> Result<()> {
    let mut source = Model::default();
    source.set_theme(original_theme())?;
    let mut p = NamedStyle::new("P", StyleKind::Paragraph);
    p.theme_color = Some(ThemeColor::Accent1);
    p.theme_font = Some(ThemeFont::Major);
    let para = source.insert_named_style(p, Style::default())?;
    let mut r = NamedStyle::new("R", StyleKind::Character);
    r.theme_color = Some(ThemeColor::Accent2);
    r.theme_font = Some(ThemeFont::Minor);
    let mark = source.insert_named_style(r, Style::default())?;
    let first = paragraph(&mut source, "12", Some(para))?;
    source.set_paragraph_properties(
        first,
        ParagraphProperties {
            characters: vec![CharacterStyle {
                bytes: 0..1,
                style: mark,
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let from = Document::new(source)?.snapshot()?;
    for has_theme in [true, false] {
        let mut dest = Model::default();
        let mut new_theme = original_theme();
        new_theme.minor = "F3".into();
        new_theme.colors.insert(ThemeColor::Accent1, [7, 8, 9]);
        if has_theme {
            dest.set_theme(new_theme.clone())?;
        }
        let doc = Document::new(dest)?;
        let pasted = paste_paragraphs(&doc, doc.snapshot()?.version(), 0, &from, &[first])?;
        let model = pasted.model();
        assert_eq!(model.theme(), has_theme.then_some(&new_theme));
        let target_p = style(model, "P");
        let target_r = style(model, "R");
        assert_eq!(
            model.resolve_style(target_p)?,
            from.model().resolve_style(para)?
        );
        assert_eq!(
            model.resolve_style(target_r)?,
            from.model().resolve_style(mark)?
        );
        assert_eq!(
            named(model, "P")?.theme_font,
            has_theme.then_some(ThemeFont::Major)
        );
        assert_eq!(named(model, "P")?.theme_color, None);
        assert_eq!(named(model, "R")?.theme_font, None);
        assert_eq!(
            named(model, "R")?.theme_color,
            has_theme.then_some(ThemeColor::Accent2)
        );
        new_theme.major = "F4".into();
        new_theme.colors.insert(ThemeColor::Accent2, [10, 11, 12]);
        let updated = doc.edit(pasted.version(), |tx| tx.set_theme(new_theme))?;
        let a = updated.model().resolve_style(target_p)?;
        let b = updated.model().resolve_style(target_r)?;
        assert_eq!(
            a.font_family.as_deref(),
            Some(if has_theme { "F4" } else { "F1" })
        );
        assert_eq!(a.color_rgb, Some([1, 2, 3]));
        assert_eq!(b.font_family.as_deref(), Some("F2"));
        assert_eq!(
            b.color_rgb,
            Some(if has_theme { [10, 11, 12] } else { [4, 5, 6] })
        );
    }
    Ok(())
}

fn list(instance: &str, format: NumberFormat, level: u8, restart: Option<u32>) -> Numbering {
    Numbering {
        instance: instance.into(),
        levels: Arc::from([
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(format),
                pattern: "%1.".into(),
                start: 1,
                restart_after: None,
                suffix: ListSuffix::Tab,
                indent: Some(720),
                first_line: Some(-360),
            },
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(NumberFormat::LowerLetter),
                pattern: "%1.%2".into(),
                start: 1,
                restart_after: Some(1),
                suffix: ListSuffix::Space,
                indent: Some(1440),
                first_line: Some(-360),
            },
        ]),
        level,
        restart,
    }
}

fn numbered(model: &mut Model, list: Numbering) -> Result<ObjectId> {
    let id = paragraph(model, "1", None)?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            flow: ParagraphFlow {
                numbering: Some(list),
                ..ParagraphFlow::default()
            },
            ..ParagraphProperties::default()
        },
    )?;
    Ok(id)
}

fn labels(snapshot: &Snapshot) -> Result<Vec<String>> {
    Ok(list_labels(snapshot.model())?
        .into_iter()
        .map(|item| item.text)
        .collect())
}

#[test]
fn imported_and_inherited_lists_share_counters_without_joining_the_target() -> Result<()> {
    let mut source = Model::default();
    let mut root = NamedStyle::new("P0", StyleKind::Paragraph);
    root.flow.numbering = Some(list("N", NumberFormat::Decimal, 0, None));
    let parent = source.insert_named_style(root, Style::default())?;
    let child = define(&mut source, "P1", "P1", Some(parent), Format::default())?;
    let ids = [
        paragraph(&mut source, "1", Some(child))?,
        numbered(&mut source, list("N", NumberFormat::Decimal, 1, None))?,
        numbered(&mut source, list("N", NumberFormat::Decimal, 0, Some(7)))?,
        numbered(&mut source, list("N_2", NumberFormat::Decimal, 0, None))?,
        numbered(&mut source, list("N", NumberFormat::UpperRoman, 0, None))?,
    ];
    let from = Document::new(source)?.snapshot()?;
    let mut target = Model::default();
    let mut unused = NamedStyle::new("T", StyleKind::Paragraph);
    unused.flow.numbering = Some(list("N_3", NumberFormat::Decimal, 0, None));
    target.insert_named_style(unused, Style::default())?;
    let left = numbered(&mut target, list("N", NumberFormat::Decimal, 0, None))?;
    let right = numbered(&mut target, list("N", NumberFormat::Decimal, 0, None))?;
    let doc = Document::new(target)?;
    let pasted = paste_paragraphs(&doc, doc.snapshot()?.version(), 1, &from, &ids)?;
    assert_eq!(
        labels(&pasted)?,
        ["1.", "1.", "1.a", "7.", "1.", "I.", "2."]
    );
    let model = pasted.model();
    let expected = ["N", "N_4", "N_4", "N_4", "N_2", "N_5", "N"];
    for (&key, instance) in model.order().iter().zip(expected) {
        assert_eq!(
            model.resolved_paragraph(key)?.1.numbering.unwrap().instance,
            instance
        );
    }
    assert!(
        model
            .paragraph_properties(model.order()[1])?
            .flow
            .numbering
            .is_none()
    );
    assert_eq!(
        named(model, "P0")?
            .flow
            .numbering
            .as_ref()
            .unwrap()
            .instance,
        "N_4"
    );
    assert_eq!(
        named(from.model(), "P0")?
            .flow
            .numbering
            .as_ref()
            .unwrap()
            .instance,
        "N"
    );
    let undone = doc.undo(pasted.version())?;
    assert_eq!(undone.model().order(), [left, right]);
    assert_eq!(labels(&undone)?, ["1.", "2."]);
    let local = paste_paragraphs(&doc, undone.version(), 1, &undone, &[left])?;
    assert_eq!(labels(&local)?, ["1.", "2.", "3."]);
    Ok(())
}

#[test]
fn preserve_large_direct_run_sets_with_boundaries_inside_graphemes() -> Result<()> {
    let count = 8192;
    let mut source = Model::default();
    let id = paragraph(&mut source, &"e\u{301}".repeat(count), None)?;
    let mut runs = Vec::with_capacity(2 * count);
    for index in 0..count {
        let at = 3 * index;
        runs.push(TextFormat {
            bytes: at..at + 1,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        });
        runs.push(TextFormat {
            bytes: at + 1..at + 3,
            format: Format {
                italic: Some(true),
                ..Format::default()
            },
        });
    }
    source.record_text_formats(id, &runs)?;
    let from = Document::new(source)?.snapshot()?;
    let doc = Document::new(Model::default())?;
    let pasted = paste_paragraphs(&doc, doc.snapshot()?.version(), 0, &from, &[id])?;
    let copy = pasted.model().order()[0];
    assert_eq!(pasted.model().text_formats(copy)?, runs);
    let empty = doc.undo(pasted.version())?;
    assert!(empty.model().order().is_empty());
    let redone = doc.redo(empty.version())?;
    assert_eq!(redone.model().text_formats(copy)?, runs);
    assert_eq!(from.model().text_formats(id)?, runs);
    Ok(())
}

#[test]
fn rejected_sources_positions_and_commits_leave_no_partial_objects_or_styles() -> Result<()> {
    let mut source = Model::default();
    let a = define(&mut source, "A", "A", None, Format::default())?;
    let first = paragraph(&mut source, "1", Some(a))?;
    let equation = source.insert(Object::Equation(Equation::Atom("1".into())))?;
    let protected = paragraph(&mut source, "2", None)?;
    source.report(DiagnosticKind::ProtectedRegion, Location::Object(protected))?;
    let from = Document::new(source)?.snapshot()?;
    let mut target = Model::default();
    let foreign = paragraph(&mut target, "3", None)?;
    let doc = Document::new(target)?;
    let base = doc.snapshot()?;
    let try_paste =
        |index, ids: &[ObjectId]| paste_paragraphs(&doc, base.version(), index, &from, ids);
    assert_eq!(
        try_paste(1, &[first, equation]).err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(
        try_paste(0, &[first, foreign]).err(),
        Some(ModelError::MissingObject(foreign))
    );
    assert_eq!(
        try_paste(2, &[first]).err(),
        Some(ModelError::InvalidPosition { index: 2, len: 1 })
    );
    assert!(matches!(
        try_paste(0, &[first, protected]),
        Err(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedRegion,
            ..
        })
    ));
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), base.version());
    assert_eq!(unchanged.model().order(), [foreign]);
    assert_eq!(unchanged.model().style_ids().count(), 0);
    assert!(!doc.can_undo(base.version())?);
    let done = try_paste(0, &[first])?;
    assert!(matches!(
        try_paste(0, &[first]),
        Err(ModelError::StaleRevision { .. })
    ));
    assert_eq!(doc.snapshot()?.version(), done.version());
    let mut locked = Model::default();
    locked.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let blocked = Document::new(locked)?;
    let old = blocked.snapshot()?;
    assert!(matches!(
        paste_paragraphs(&blocked, old.version(), 0, &from, &[first]),
        Err(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedStructure,
            ..
        })
    ));
    let current = blocked.snapshot()?;
    assert_eq!(current.version(), old.version());
    assert!(current.model().order().is_empty());
    assert_eq!(current.model().style_ids().count(), 0);
    assert!(!blocked.can_undo(old.version())?);
    let readonly = Document::new_read_only(Model::default())?;
    let version = readonly.snapshot()?.version();
    assert_eq!(
        paste_paragraphs(&readonly, version, 0, &from, &[first]).err(),
        Some(ModelError::ReadOnly)
    );
    Ok(())
}

fn link(bytes: std::ops::Range<usize>) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Hyperlink("https://example.org/".into()),
    }
}

fn refer(model: &mut Model, id: ObjectId, references: Vec<TextReference>) -> Result<()> {
    let properties = ParagraphProperties {
        references,
        ..ParagraphProperties::default()
    };
    model.set_paragraph_properties(id, properties)
}

fn bold(model: &mut Model, id: ObjectId, bytes: std::ops::Range<usize>) -> Result<()> {
    let format = Format {
        bold: Some(true),
        ..Format::default()
    };
    model.set_text_format(id, bytes, format)
}

fn words(model: &Model, id: ObjectId) -> Result<&str> {
    EditTarget::Object(id).text(model)
}

fn strong(model: &Model, id: ObjectId) -> Result<Vec<std::ops::Range<usize>>> {
    let runs = model.text_formats(id)?.iter();
    let runs = runs.filter(|run| run.format.bold == Some(true));
    Ok(runs.map(|run| run.bytes.clone()).collect())
}

fn put(
    doc: &Document,
    clip: &Clip,
    local: bool,
    at: (ObjectId, std::ops::Range<usize>),
) -> Result<(Snapshot, BodyPaste)> {
    let mut done = None;
    let next = doc.edit(doc.snapshot()?.version(), |tx| {
        done = Some(paste_body(tx, clip, local, at)?);
        Ok(())
    })?;
    Ok((next, done.unwrap()))
}

#[test]
fn a_part_of_a_line_keeps_its_letters_and_links_and_not_those_of_its_neighbours() -> Result<()> {
    let mut source = Model::default();
    let from = paragraph(&mut source, "red link end", None)?;
    bold(&mut source, from, 0..3)?;
    refer(&mut source, from, vec![link(4..8)])?;
    let part = ClipPart {
        object: from,
        bytes: Some(1..6),
    };
    let source = Document::new(source)?.snapshot()?;
    let clip = Clip::new(source, ClipContent::Body(vec![part]))?;

    let mut target = Model::default();
    let plain = paragraph(&mut target, "abXcd", None)?;
    let loud = paragraph(&mut target, "abcd", None)?;
    bold(&mut target, loud, 0..4)?;
    let linked = paragraph(&mut target, "abcd", None)?;
    refer(&mut target, linked, vec![link(0..4)])?;
    let edge = paragraph(&mut target, "abcd", None)?;
    refer(&mut target, edge, vec![link(0..4)])?;
    let doc = Document::new(target)?;

    let (next, done) = put(&doc, &clip, false, (plain, 2..3))?;
    assert_eq!(words(next.model(), plain)?, "abed licd");
    assert_eq!(done.end, (plain, 7));
    assert!(done.objects.is_empty());
    assert!(strong(next.model(), plain)?.iter().eq([&(2..4)]));
    let references = &next.model().paragraph_properties(plain)?.references;
    assert_eq!(references, &[link(5..7)]);

    let (next, _) = put(&doc, &clip, false, (loud, 2..2))?;
    assert_eq!(strong(next.model(), loud)?, [0..4, 7..9]);

    // Inside a link the text joins that link.
    let (next, _) = put(&doc, &clip, false, (linked, 2..2))?;
    let references = &next.model().paragraph_properties(linked)?.references;
    assert_eq!(references, &[link(0..9)]);
    // At either edge it stays outside.
    for (at, expected) in [(0, [link(3..5), link(5..9)]), (4, [link(0..4), link(7..9)])] {
        let (next, _) = put(&doc, &clip, false, (edge, at..at))?;
        let references = &next.model().paragraph_properties(edge)?.references;
        assert_eq!(references, &expected);
        doc.undo(next.version())?;
    }
    Ok(())
}

#[test]
fn a_split_moves_the_rest_with_its_link_and_a_bookmark_stays_unique() -> Result<()> {
    let mut model = Model::default();
    let first = paragraph(&mut model, "one two", None)?;
    let middle = paragraph(&mut model, "named", None)?;
    let name = TextReference {
        bytes: 0..5,
        kind: ReferenceKind::Bookmark("here".into()),
    };
    refer(&mut model, middle, vec![name.clone()])?;
    let last = paragraph(&mut model, "three four", None)?;
    let into = paragraph(&mut model, "abcd", None)?;
    refer(&mut model, into, vec![link(2..4)])?;
    bold(&mut model, into, 3..4)?;
    let doc = Document::new(model)?;
    let part = |object, bytes| ClipPart { object, bytes };
    let parts = vec![
        part(first, Some(4..7)),
        part(middle, None),
        part(last, Some(0..5)),
    ];
    let clip = Clip::new(doc.snapshot()?, ClipContent::Body(parts))?;
    let before = doc.snapshot()?;
    let (next, done) = put(&doc, &clip, true, (into, 2..2))?;
    let model = next.model();
    let order = model.order();
    let texts: Vec<_> = order
        .iter()
        .map(|&id| words(model, id))
        .collect::<Result<_>>()?;
    assert_eq!(
        texts,
        [
            "one two",
            "named",
            "three four",
            "abtwo",
            "named",
            "threecd"
        ]
    );
    assert_eq!(done.end, (order[5], 5));
    assert_eq!(done.objects, [order[4]]);
    assert_eq!(model.paragraph_properties(into)?.references, []);
    assert_eq!(
        model.paragraph_properties(order[5])?.references,
        [link(5..7)]
    );
    assert!(strong(model, order[5])?.iter().eq([&(6..7)]));
    assert_eq!(model.paragraph_properties(middle)?.references, [name]);
    assert_eq!(model.paragraph_properties(order[4])?.references, []);
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.model().order(), before.model().order());
    assert_eq!(words(undone.model(), into)?, "abcd");
    Ok(())
}

fn at(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn plain(texts: &[&str]) -> Table {
    let mut table = Table::new(1, texts.len() as u32).unwrap();
    for (column, text) in (0..).zip(texts) {
        let cell = Cell {
            text: (*text).into(),
            ..Cell::default()
        };
        table.set(0, column, cell).unwrap();
    }
    table
}

/// A table of one row whose cells hold blocks.
fn row(model: &mut Model, texts: &[&str]) -> Result<ObjectId> {
    let id = model.insert(Object::Table(plain(texts)))?;
    model.adopt_cells(id)?;
    Ok(id)
}

fn picture() -> Object {
    let data = PictureData::new(vec![0].into(), 1, 1).unwrap();
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 12700,
        height_emu: 12700,
        shape: Shape::Picture(Picture {
            data,
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    })
}

/// The text of paragraphs, "#" for tables and "*" for everything else.
fn shown(model: &Model, ids: &[ObjectId]) -> Result<Vec<String>> {
    ids.iter()
        .map(|&id| {
            Ok(match model.object(id)? {
                Object::Paragraph(text) => text.clone(),
                Object::Table(_) => "#".into(),
                _ => "*".into(),
            })
        })
        .collect()
}

fn clip(source: &Snapshot, objects: &[ObjectId]) -> Result<Clip> {
    let parts = objects.iter().map(|&object| ClipPart {
        object,
        bytes: None,
    });
    Clip::new(source.clone(), ClipContent::Body(parts.collect()))
}

#[test]
fn list_numbers_run_through_the_body_and_cells_in_reading_order() -> Result<()> {
    let mut model = Model::default();
    let item = || list("N", NumberFormat::Decimal, 0, None);
    let first = numbered(&mut model, item())?;
    let table = row(&mut model, &["a", "b"])?;
    let last = numbered(&mut model, item())?;
    let mut expected = vec![first];
    for column in 0..2 {
        let block = model.story(at(table, column))?[0];
        let flow = ParagraphFlow {
            numbering: Some(item()),
            ..ParagraphFlow::default()
        };
        let properties = ParagraphProperties {
            flow,
            ..ParagraphProperties::default()
        };
        model.set_paragraph_properties(block, properties)?;
        expected.push(block);
    }
    expected.push(last);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let items = list_labels(base.model())?;
    let order: Vec<_> = items.iter().map(|item| item.paragraph).collect();
    assert_eq!(order, expected);
    assert_eq!(labels(&base)?, ["1.", "2.", "3.", "4."]);
    let less = doc.edit(base.version(), |tx| tx.remove(table).map(drop))?;
    assert_eq!(labels(&less)?, ["1.", "2."]);
    assert_eq!(labels(&doc.undo(less.version())?)?.len(), 4);
    Ok(())
}

#[test]
fn a_pasted_table_brings_everything_in_its_cells() -> Result<()> {
    let mut source = Model::default();
    let strong = Format {
        bold: Some(true),
        ..Format::default()
    };
    let named = define(&mut source, "P", "P", None, strong)?;
    let table = row(&mut source, &["one", "two"])?;
    let (a, b) = (
        source.story(at(table, 0))?[0],
        source.story(at(table, 1))?[0],
    );
    source.set_style(a, Some(named))?;
    let name = TextReference {
        bytes: 0..3,
        kind: ReferenceKind::Bookmark("here".into()),
    };
    let note = TextReference {
        bytes: 3..3,
        kind: ReferenceKind::Footnote(Note {
            body: "n".into(),
            ..Note::default()
        }),
    };
    let properties = ParagraphProperties {
        flow: ParagraphFlow {
            numbering: Some(list("N", NumberFormat::Decimal, 0, None)),
            ..ParagraphFlow::default()
        },
        references: vec![name.clone(), note.clone()],
        ..ParagraphProperties::default()
    };
    source.set_paragraph_properties(a, properties)?;
    let image = source.insert_in_cell(at(table, 0), 1, picture())?;
    source.set_picture_anchor(image, a, 1)?;
    let inner = source.insert_in_cell(at(table, 1), 0, Object::Table(plain(&["in"])))?;
    source.adopt_cells(inner)?;
    let thread = CommentThread {
        resolved: true,
        replies: vec![
            CommentReply {
                author: "B".into(),
                created_unix_ms: 1,
                text: "2".into(),
                parent: None,
            },
            CommentReply {
                author: String::new(),
                created_unix_ms: 2,
                text: String::new(),
                parent: Some(0),
            },
        ],
    };
    let comment = Comment {
        target: CommentTarget::Text {
            paragraph: b,
            bytes: 0..3,
        },
        author: "A".into(),
        created_unix_ms: 0,
        text: "1".into(),
    };
    source.record_comment(comment, thread.clone())?;
    let source = Document::new(source)?.snapshot()?;
    let clip = clip(&source, &[table])?;

    let mut target = Model::default();
    let into = paragraph(&mut target, "abcd", None)?;
    let other = row(&mut target, &["x"])?;
    let used = target.story(at(other, 0))?[0];
    let flow = ParagraphFlow {
        numbering: Some(list("N", NumberFormat::UpperRoman, 0, None)),
        ..ParagraphFlow::default()
    };
    let properties = ParagraphProperties {
        flow,
        ..ParagraphProperties::default()
    };
    target.set_paragraph_properties(used, properties)?;
    let doc = Document::new(target)?;
    let base = doc.snapshot()?;
    let (next, done) = put(&doc, &clip, false, (into, 2..2))?;
    let model = next.model();
    assert_eq!(shown(model, model.order())?, ["ab", "#", "cd", "#"]);
    let copy = model.order()[1];
    assert_eq!(done.objects, [copy]);
    assert_eq!(done.end, (model.order()[2], 0));
    let first = model.story(at(copy, 0))?;
    assert_eq!(shown(model, first)?, ["one", "*"]);
    assert_eq!(model.object_style(first[0])?, Some(style(model, "P")));
    let properties = model.paragraph_properties(first[0])?;
    assert_eq!(properties.references, [name, note.clone()]);
    // The list in the cell of the target keeps its name and its numbers to itself.
    assert_eq!(properties.flow.numbering.as_ref().unwrap().instance, "N_2");
    assert_eq!(model.picture_anchor(first[1])?, Some((first[0], 1)));
    let second = model.story(at(copy, 1))?;
    assert_eq!(shown(model, second)?, ["#", "two"]);
    let nested = model.story(at(second[0], 0))?;
    assert_eq!(shown(model, nested)?, ["in"]);
    let comments: Vec<_> = model.comments().collect();
    assert_eq!(comments.len(), 1);
    assert_eq!(
        comments[0].1.target,
        CommentTarget::Text {
            paragraph: second[1],
            bytes: 0..3
        }
    );
    assert_eq!(model.comment_thread(comments[0].0)?, &thread);

    let (again, done) = put(&doc, &clip, false, (into, 0..0))?;
    let model = again.model();
    let twice = model.story(at(done.objects[0], 0))?[0];
    // The bookmark is taken by now, and the note is not part of it.
    assert_eq!(model.paragraph_properties(twice)?.references, [note]);
    assert_eq!(model.comments().count(), 2);
    let undone = doc.undo(doc.undo(again.version())?.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    assert_eq!(undone.model().comments().count(), 0);
    Ok(())
}

#[test]
fn a_paste_into_a_cell_stays_in_it_and_ends_it_with_a_paragraph() -> Result<()> {
    let mut source = Model::default();
    let line = paragraph(&mut source, "x", None)?;
    let table = row(&mut source, &["N"])?;
    let owner = paragraph(&mut source, "pq", None)?;
    let image = source.insert(picture())?;
    source.set_picture_anchor(image, owner, 1)?;
    let source = Document::new(source)?.snapshot()?;
    let blocks = clip(&source, &[line, table])?;

    let mut target = Model::default();
    let id = row(&mut target, &["ab", "c"])?;
    let (ab, c) = (target.story(at(id, 0))?[0], target.story(at(id, 1))?[0]);
    let doc = Document::new(target)?;
    let base = doc.snapshot()?;
    for (byte, expected) in [
        (0, &["x", "#", "ab"][..]),
        (1, &["a", "x", "#", "b"][..]),
        (2, &["ab", "x", "#", ""][..]),
    ] {
        let (next, done) = put(&doc, &blocks, false, (ab, byte..byte))?;
        let model = next.model();
        let story = model.story(at(id, 0))?;
        assert_eq!(shown(model, story)?, expected);
        assert_eq!(done.end, (story[story.len() - 1], 0));
        assert_eq!(model.order(), [id]);
        doc.undo(next.version())?;
    }
    let parts = vec![
        ClipPart {
            object: owner,
            bytes: Some(0..2),
        },
        ClipPart {
            object: image,
            bytes: None,
        },
    ];
    let parts = Clip::new(source, ClipContent::Body(parts))?;
    let (next, done) = put(&doc, &parts, false, (c, 1..1))?;
    let model = next.model();
    let story = model.story(at(id, 1))?;
    assert_eq!(shown(model, story)?, ["cpq", "*"]);
    assert_eq!(model.picture_anchor(story[1])?, Some((c, 2)));
    assert_eq!(done.end, (c, 3));
    assert_eq!(model.order(), [id]);
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    Ok(())
}

#[test]
fn a_chart_in_a_pasted_cell_and_a_section_for_a_cell_are_refused_as_a_whole() -> Result<()> {
    let mut source = Model::default();
    let charted = row(&mut source, &["a"])?;
    let data = source.insert(Object::Table(plain(&["1"])))?;
    let values = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    let series = Series::new("N".into(), ChartKind::Line, values);
    let chart = Object::Chart(Chart::new("T".into(), vec![series]));
    let chart = source.insert_in_cell(at(charted, 0), 0, chart)?;
    source.own_chart_data(chart, data)?;
    let divided = paragraph(&mut source, "s", None)?;
    let properties = ParagraphProperties {
        section: Some(Box::new(Section::default())),
        ..ParagraphProperties::default()
    };
    source.set_paragraph_properties(divided, properties)?;
    let source = Document::new(source)?.snapshot()?;
    let mut target = Model::default();
    let id = row(&mut target, &["ab"])?;
    let into = target.story(at(id, 0))?[0];
    let doc = Document::new(target)?;
    let base = doc.snapshot()?;
    for object in [charted, divided] {
        let clip = clip(&source, &[object])?;
        let refused = put(&doc, &clip, false, (into, 1..1));
        assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
        assert_eq!(doc.snapshot()?.version(), base.version());
    }
    Ok(())
}
