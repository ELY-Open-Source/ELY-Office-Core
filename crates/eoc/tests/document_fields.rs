use std::num::NonZeroU32;
use std::ops::Range;

use eoc::doc::{
    FieldCommand, FieldId, OutputPage, PaginationError, PrintOptions, ReferenceError, paginate,
    paginate_for_print, reference_index, refresh_fields,
};
use eoc::model::{
    BodyField, DocumentId, ModelError, Object, ObjectId, ParagraphFormat, ParagraphProperties,
    ReferenceKind, Snapshot, TextReference,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{Conformance, EditTarget, FileError, FileFormat, Input, OdfVersion, SaveTarget, Session};

type Result<T> = std::result::Result<T, FileError>;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const MANUAL: &str = "EOC\t7\n12\t9";
const NUMBERED: &str = "EOC\t7\n12\t2";
const REBUILT: &str = "形式\t7\n形势\t2";
const CACHED: (&str, [bool; 3]) = ("8/9/6", [true; 3]);
const PARTIAL: (&str, [bool; 3]) = ("8/II/6", [true, false, true]);
const ALL: (&str, [bool; 3]) = ("2/II/2", [false; 3]);
const TOTAL: &str = r" NUMPAGES \* ROMAN \* MERGEFORMAT ";
const TOC: &str = r#" TOC \o "1-2" \h \z \u "#;
const FIRST: &str = r" PAGEREF B1 \h ";
const SECOND: &str = r" PAGEREF B2 \h ";

fn field(bytes: Range<usize>, instruction: &str, locked: bool, dirty: bool) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked,
            dirty,
        }),
    }
}

fn contents(text: &str, parent_dirty: bool, page_dirty: bool) -> Vec<TextReference> {
    let first = text.find('\t').unwrap() + 1;
    let second = text.rfind('\t').unwrap() + 1;
    vec![
        field(0..text.len(), TOC, false, parent_dirty),
        field(first..first + 1, FIRST, true, true),
        field(second..text.len(), SECOND, false, page_dirty),
    ]
}

fn fixture(class: Conformance, broken: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let key = session.create(FileFormat::Docx(class))?;
    let doc = session.document(key)?;
    let initial = doc.snapshot()?;
    let toc = initial.model().order()[0];
    let prepared = doc.edit(initial.version(), |tx| {
        tx.replace(toc, Object::Paragraph(MANUAL.into()))?;
        tx.set_paragraph_properties(
            toc,
            ParagraphProperties {
                references: contents(MANUAL, true, true),
                ..Default::default()
            },
        )?;
        for (level, label, name) in [(1, "形式", "B1"), (2, "形势", "B2")] {
            let id = tx.insert(Object::Paragraph(label.into()))?;
            tx.set_paragraph_format(
                id,
                ParagraphFormat {
                    heading_level: NonZeroU32::new(level),
                    ..Default::default()
                },
            )?;
            let mut props = ParagraphProperties::default();
            if level == 2 {
                props.flow.page_break_before = Some(true);
            }
            if !broken || level == 1 {
                props.references.push(TextReference {
                    bytes: 0..label.len(),
                    kind: ReferenceKind::Bookmark(name.into()),
                });
            }
            tx.set_paragraph_properties(id, props)?;
        }
        let counts = tx.insert(Object::Paragraph("8/9/6".into()))?;
        tx.set_paragraph_properties(
            counts,
            ParagraphProperties {
                references: vec![
                    field(0..1, "PAGE", false, true),
                    field(2..3, TOTAL, false, true),
                    field(4..5, "SECTIONPAGES", false, true),
                ],
                ..Default::default()
            },
        )
    })?;
    session.encode(&prepared, SaveTarget::NewFile)
}

fn fonts(session: &Session<'_>, key: DocumentId) -> Fonts {
    let mut fonts = session.document_fonts(key).unwrap();
    for font in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(font.into()).unwrap();
    }
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn ids(snapshot: &Snapshot) -> [FieldId; 6] {
    let nav = reference_index(snapshot.model()).unwrap();
    let fields: [FieldId; 6] = nav.fields.try_into().unwrap();
    assert_eq!(nav.outline.len(), 2);
    assert_eq!(nav.parents.len(), 2);
    assert_eq!(nav.parents[&fields[1]], fields[0]);
    assert_eq!(nav.parents[&fields[2]], fields[0]);
    fields
}

fn check(
    snapshot: &Snapshot,
    text: &str,
    parent_dirty: bool,
    page_dirty: bool,
    (counts, dirty): (&str, [bool; 3]),
) -> Result<()> {
    let model = snapshot.model();
    let &[toc, first, second, total] = model.order() else {
        return Err(FileError::InvalidPackage);
    };
    let fields = ids(snapshot);
    let nav = reference_index(model).unwrap();
    assert_eq!(nav.destinations[&fields[1]].paragraph, first);
    assert_eq!(nav.destinations[&fields[2]].paragraph, second);
    assert_eq!(EditTarget::Object(toc).text(model)?, text);
    assert_eq!(
        model.paragraph_properties(toc)?.references,
        contents(text, parent_dirty, page_dirty)
    );
    assert_eq!(EditTarget::Object(total).text(model)?, counts);
    let slash = counts.rfind('/').unwrap();
    assert_eq!(
        model.paragraph_properties(total)?.references,
        [
            field(0..1, "PAGE", false, dirty[0]),
            field(2..slash, TOTAL, false, dirty[1]),
            field(slash + 1..counts.len(), "SECTIONPAGES", false, dirty[2]),
        ]
    );
    Ok(())
}

fn roundtrip(session: &Session<'_>, current: &Snapshot, class: Conformance) -> Result<Snapshot> {
    let bytes = session.encode(current, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let key = copy.open_bytes(&bytes)?;
    assert_eq!(copy.input(key)?, Input::Document(FileFormat::Docx(class)));
    let doc = copy.document(key)?;
    let saved = doc.snapshot()?;
    assert!(!doc.can_undo(saved.version())?);
    Ok(saved)
}

fn printed(page: &OutputPage, id: ObjectId) -> String {
    page.lines
        .iter()
        .filter(|line| line.object == id)
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

#[test]
fn contents_pages_keep_manual_labels_then_rebuild_uses_headings_and_preserves_the_locked_page()
-> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.open_bytes(&fixture(class, false)?)?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        check(&base, MANUAL, true, true, CACHED)?;
        let toc = ids(&base)[0];
        let options = options();
        let pages = paginate(&base, &mut fonts, &options).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(printed(&pages[0], toc.paragraph), MANUAL);
        assert_eq!(printed(&pages[0], base.model().order()[1]), "形式");
        assert_eq!(printed(&pages[1], base.model().order()[2]), "形势");
        let numbered = refresh_fields(
            doc,
            &base,
            &mut fonts,
            &options,
            FieldCommand::ContentsPages(toc),
        )
        .unwrap();
        check(&numbered, NUMBERED, false, false, CACHED)?;
        check(
            &roundtrip(&session, &numbered, class)?,
            NUMBERED,
            false,
            false,
            CACHED,
        )?;
        let rebuilt = refresh_fields(
            doc,
            &numbered,
            &mut fonts,
            &options,
            FieldCommand::RebuildContents(toc),
        )
        .unwrap();
        check(&rebuilt, REBUILT, false, false, CACHED)?;
        check(
            &roundtrip(&session, &rebuilt, class)?,
            REBUILT,
            false,
            false,
            CACHED,
        )?;
        let unchanged = refresh_fields(
            doc,
            &rebuilt,
            &mut fonts,
            &options,
            FieldCommand::RebuildContents(toc),
        )
        .unwrap();
        assert_eq!(unchanged.version(), rebuilt.version());
        let previous = doc.undo(rebuilt.version())?;
        check(&previous, NUMBERED, false, false, CACHED)?;
        let original = doc.undo(previous.version())?;
        check(&original, MANUAL, true, true, CACHED)?;
        assert!(!doc.can_undo(original.version())?);
        let numbered = doc.redo(original.version())?;
        let restored = doc.redo(numbered.version())?;
        check(&restored, REBUILT, false, false, CACHED)?;
        assert!(!doc.can_redo(restored.version())?);
    }
    Ok(())
}

#[test]
fn explicit_refresh_changes_only_the_selected_unlocked_fields_in_one_history_step() -> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.open_bytes(&fixture(class, false)?)?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        let [_, locked, child, _, total, _] = ids(&base);
        let options = options();
        let keep = refresh_fields(
            doc,
            &base,
            &mut fonts,
            &options,
            FieldCommand::Update(&[locked]),
        )
        .unwrap();
        assert_eq!(keep.version(), base.version());
        assert!(!doc.can_undo(keep.version())?);
        let selected = [locked, child, total];
        let command = FieldCommand::Update(&selected);
        let changed = refresh_fields(doc, &base, &mut fonts, &options, command).unwrap();
        check(&changed, NUMBERED, true, false, PARTIAL)?;
        check(
            &roundtrip(&session, &changed, class)?,
            NUMBERED,
            true,
            false,
            PARTIAL,
        )?;
        assert!(matches!(
            refresh_fields(doc, &base, &mut fonts, &options, command),
            Err(PaginationError::Model(ModelError::StaleRevision { .. }))
        ));
        assert_eq!(doc.snapshot()?.version(), changed.version());
        let restored = doc.undo(changed.version())?;
        check(&restored, MANUAL, true, true, CACHED)?;
        assert!(!doc.can_undo(restored.version())?);
        let redone = doc.redo(restored.version())?;
        check(&redone, NUMBERED, true, false, PARTIAL)?;
    }
    Ok(())
}

#[test]
fn print_refresh_uses_an_isolated_snapshot_and_never_updates_the_open_document() -> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.open_bytes(&fixture(class, false)?)?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        let original = session.encode(&base, SaveTarget::NewFile)?;
        let [toc, _, _, counts, _, _] = ids(&base);
        let mut options = options();
        let (cached, pages) = paginate_for_print(&base, &mut fonts, &options).unwrap();
        check(&cached, MANUAL, true, true, CACHED)?;
        assert_eq!(printed(&pages[0], toc.paragraph), MANUAL);
        assert_eq!(printed(&pages[1], counts.paragraph), CACHED.0);
        options.update_fields = true;
        let (preview, pages) = paginate_for_print(&base, &mut fonts, &options).unwrap();
        check(&preview, REBUILT, false, false, ALL)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(printed(&pages[0], toc.paragraph), REBUILT);
        assert_eq!(printed(&pages[1], counts.paragraph), ALL.0);
        let current = doc.snapshot()?;
        assert_eq!(current.version(), base.version());
        assert!(!doc.can_undo(current.version())?);
        check(&current, MANUAL, true, true, CACHED)?;
        assert_eq!(session.encode(&current, SaveTarget::NewFile)?, original);
    }
    Ok(())
}

#[test]
fn a_missing_target_identifies_the_nested_field_and_blocks_the_entire_refresh() -> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.open_bytes(&fixture(class, true)?)?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        let original = session.encode(&base, SaveTarget::NewFile)?;
        let [toc, _, child, _, total, _] = ids(&base);
        let fields = [total, child];
        for command in [
            FieldCommand::Update(&fields),
            FieldCommand::ContentsPages(toc),
            FieldCommand::RebuildContents(toc),
        ] {
            let result = refresh_fields(doc, &base, &mut fonts, &options(), command);
            assert!(matches!(result, Err(PaginationError::Reference(
                ReferenceError::MissingBookmark {field, name}
            )) if field == child && name == "B2"));
            assert_eq!(doc.snapshot()?.version(), base.version());
            assert!(!doc.can_undo(base.version())?);
        }
        assert_eq!(
            session.encode(&doc.snapshot()?, SaveTarget::NewFile)?,
            original
        );
    }
    Ok(())
}

#[test]
fn a_locked_contents_field_also_protects_its_unlocked_child_during_refresh_and_print() -> Result<()>
{
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.open_bytes(&fixture(class, true)?)?;
        let doc = session.document(key)?;
        let base = doc.snapshot()?;
        let toc = ids(&base)[0];
        let mut props = base.model().paragraph_properties(toc.paragraph)?.clone();
        props.references[0] = field(0..MANUAL.len(), TOC, true, true);
        let locked = doc.edit(base.version(), |tx| {
            tx.set_paragraph_properties(toc.paragraph, props.clone())
        })?;
        let mut reopened = Session::default();
        let key = reopened.open_bytes(&session.encode(&locked, SaveTarget::NewFile)?)?;
        let doc = reopened.document(key)?;
        let base = doc.snapshot()?;
        let [toc, _, child, _, total, _] = ids(&base);
        assert_eq!(
            base.model().paragraph_properties(toc.paragraph)?.references,
            props.references
        );
        let mut fonts = fonts(&reopened, key);
        let mut options = options();
        let unchanged = refresh_fields(
            doc,
            &base,
            &mut fonts,
            &options,
            FieldCommand::Update(&[child]),
        )
        .unwrap();
        assert_eq!(unchanged.version(), base.version());
        options.update_fields = true;
        let (preview, pages) = paginate_for_print(&base, &mut fonts, &options).unwrap();
        assert_eq!(printed(&pages[0], toc.paragraph), MANUAL);
        assert_eq!(
            preview
                .model()
                .paragraph_properties(toc.paragraph)?
                .references,
            props.references
        );
        assert_eq!(printed(&pages[1], total.paragraph), ALL.0);
        assert!(!doc.can_undo(base.version())?);
    }
    Ok(())
}

fn alphabetic_fields(name: &str, switch: &str, value: &str) -> Vec<TextReference> {
    let mut start = 0;
    value
        .split('/')
        .zip([r" \r 26", "", "", r" \r 52", ""])
        .map(|(label, reset)| {
            let end = start + label.len();
            let item = field(
                start..end,
                &format!(r"SEQ {name}{reset} \* {switch}"),
                false,
                false,
            );
            start = end + 1;
            item
        })
        .collect()
}

#[test]
fn odt_alphabetic_fields_keep_repeated_letters_across_refresh_and_reopen() -> Result<()> {
    const CACHED_LETTERS: &str = "0/0/0/0/0";
    let examples = [
        ("EOC", "ALPHABETIC", "Z/AA/BB/ZZ/AAA"),
        ("EOC2", "alphabetic", "z/aa/bb/zz/aaa"),
    ];
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let format = FileFormat::Odt(version);
        let mut source = Session::default();
        let key = source.create(format)?;
        let doc = source.document(key)?;
        let initial = doc.snapshot()?;
        let changed = doc.edit(initial.version(), |tx| {
            for (i, (name, switch, _)) in examples.into_iter().enumerate() {
                let value = Object::Paragraph(CACHED_LETTERS.into());
                let id = if i == 0 {
                    let id = initial.model().order()[0];
                    tx.replace(id, value)?;
                    id
                } else {
                    tx.insert(value)?
                };
                tx.set_paragraph_properties(
                    id,
                    ParagraphProperties {
                        references: alphabetic_fields(name, switch, CACHED_LETTERS),
                        ..Default::default()
                    },
                )?;
            }
            Ok(())
        })?;
        let mut session = Session::default();
        let key = session.open_bytes(&source.encode(&changed, SaveTarget::NewFile)?)?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let index = reference_index(start.model()).unwrap();
        assert_eq!(index.fields.len(), 10);
        let mut fonts = fonts(&session, key);
        let updated = refresh_fields(
            doc,
            &start,
            &mut fonts,
            &options(),
            FieldCommand::Update(&index.fields),
        )
        .unwrap();
        let mut copy = Session::default();
        let key = copy.open_bytes(&session.encode(&updated, SaveTarget::NewFile)?)?;
        assert_eq!(copy.input(key)?, Input::Document(format));
        let reopened = copy.document(key)?.snapshot()?;
        for snapshot in [&updated, &reopened] {
            let model = snapshot.model();
            assert_eq!(model.order().len(), 2);
            for (&id, (name, switch, expected)) in model.order().iter().zip(examples) {
                assert_eq!(EditTarget::Object(id).text(model)?, expected);
                assert_eq!(
                    model.paragraph_properties(id)?.references,
                    alphabetic_fields(name, switch, expected)
                );
            }
        }
        let restored = doc.undo(updated.version())?;
        for &id in restored.model().order() {
            assert_eq!(
                EditTarget::Object(id).text(restored.model())?,
                CACHED_LETTERS
            );
            assert_eq!(
                restored.model().paragraph_properties(id)?,
                start.model().paragraph_properties(id)?
            );
        }
    }
    Ok(())
}
