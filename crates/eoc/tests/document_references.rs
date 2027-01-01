use std::collections::BTreeMap;
use std::ops::Range;

use eoc::doc::{FieldPages, FieldUpdate, reference_index, update_fields};
use eoc::model::{
    BodyField, EditTarget, Note, Object, ParagraphFormat, ParagraphProperties,
    ReferenceKind::{self, Bookmark, Endnote, Field, Footnote, Hyperlink, IndexEntry},
    TextReference,
};
use eoc::{Conformance, FileFormat, OdfVersion};
use eoc_io::{Package, Result};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];

fn at(bytes: Range<usize>, kind: ReferenceKind) -> TextReference {
    TextReference { bytes, kind }
}

fn properties(references: Vec<TextReference>) -> ParagraphProperties {
    ParagraphProperties {
        references,
        ..Default::default()
    }
}

fn field(instruction: &str) -> ReferenceKind {
    Field(BodyField {
        instruction: instruction.to_owned(),
        dirty: false,
        locked: false,
    })
}

fn note(citation: Option<&str>, body: &str) -> Note {
    Note {
        citation: citation.map(str::to_owned),
        body: body.to_owned(),
        format: Default::default(),
    }
}

#[test]
fn bookmarks_and_hyperlinks_survive_relocating_their_utf8_endpoints() -> Result<()> {
    for format in FORMATS {
        let (file, doc) = Package::create(format)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        let url = "https://example.invalid/?a=1&b=2";
        let snapshot = doc.edit(initial.version(), |tx| {
            tx.replace(first, Object::Paragraph("A初版B".into()))?;
            tx.set_paragraph_properties(
                first,
                properties(vec![at(1..7, Bookmark("EOC1".into()))]),
            )?;
            let second = tx.insert(Object::Paragraph("AB CD EF".into()))?;
            tx.set_paragraph_properties(
                second,
                properties(vec![
                    at(0..2, Hyperlink("#EOC1".into())),
                    at(3..5, Hyperlink(url.into())),
                    at(6..8, Hyperlink(url.into())),
                ]),
            )
        })?;
        let bytes = file.encode(&snapshot)?;
        let (file, doc) = Package::open(&bytes)?;
        let opened = doc.snapshot()?;
        let &[first, second] = opened.model().order() else {
            panic!("{format:?}")
        };
        let index = reference_index(opened.model()).unwrap();
        assert_eq!(index.internal_link("#EOC1").unwrap().bytes, 1..7);
        assert_eq!(index.hyperlinks[url].len(), 2);
        let snapshot = doc.edit(opened.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(first), &[(1..7, "修订后")])?;
            tx.replace_utf8(
                EditTarget::Object(second),
                &[(0..2, "形式"), (6..8, "形势")],
            )
        })?;
        let data = file.encode(&snapshot)?;
        let (_, doc) = Package::open(&data)?;
        let final_state = doc.snapshot()?;
        let index = reference_index(final_state.model()).unwrap();
        let destination = index.internal_link("#EOC1").unwrap();
        assert_eq!(destination.bytes, 1..10);
        assert_eq!(
            &EditTarget::Object(destination.paragraph).text(final_state.model())?
                [destination.bytes.clone()],
            "修订后"
        );
        assert_eq!(
            index.hyperlinks[url]
                .iter()
                .map(|p| p.bytes.clone())
                .collect::<Vec<_>>(),
            [7..9, 10..16]
        );
        assert_eq!(index.hyperlinks["#EOC1"][0].bytes, 0..6);
    }
    Ok(())
}

#[test]
fn note_bodies_and_index_marks_are_not_repeated_in_visible_text() -> Result<()> {
    for format in FORMATS {
        let (file, doc) = Package::create(format)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        let refs = vec![
            at(1..1, Footnote(note(None, "形式"))),
            at(2..2, IndexEntry("EOC".into())),
            at(3..3, Endnote(note(Some("*"), "形势"))),
        ];
        let snapshot = doc.edit(initial.version(), |tx| {
            tx.replace(first, Object::Paragraph("ABCD".into()))?;
            tx.set_paragraph_properties(first, properties(refs.clone()))
        })?;
        let bytes = file.encode(&snapshot)?;
        let (file, doc) = Package::open(&bytes)?;
        let opened = doc.snapshot()?;
        let first = opened.model().order()[0];
        assert_eq!(
            opened.model().object(first)?,
            &Object::Paragraph("ABCD".into())
        );
        let mut props = opened.model().paragraph_properties(first)?.clone();
        assert_eq!(props.references, refs, "{format:?}");
        props.references[0].kind = Footnote(note(None, "修订后往返校验文本"));
        let snapshot = doc.edit(opened.version(), |tx| {
            tx.set_paragraph_properties(first, props.clone())
        })?;
        let (_, reopened) = Package::open(&file.encode(&snapshot)?)?;
        let again = reopened.snapshot()?;
        let first_again = again.model().order()[0];
        assert_eq!(
            again.model().paragraph_properties(first_again)?.references,
            props.references
        );
        let restored = doc.undo(snapshot.version())?;
        assert_eq!(
            restored.model().paragraph_properties(first)?.references,
            refs
        );
        let cleared = doc.edit(restored.version(), |tx| {
            tx.set_paragraph_properties(first, properties(Vec::new()))
        })?;
        let (_, reopened) = Package::open(&file.encode(&cleared)?)?;
        let clean = reopened.snapshot()?;
        assert!(
            clean
                .model()
                .paragraph_properties(clean.model().order()[0])?
                .references
                .is_empty()
        );
    }
    Ok(())
}

#[test]
fn update_selected_cached_fields_then_save_reopen_and_update_a_different_field() -> Result<()> {
    for format in FORMATS {
        let (file, doc) = Package::create(format)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        let snapshot = doc.edit(initial.version(), |tx| {
            tx.replace(first, Object::Paragraph("形式".into()))?;
            tx.set_paragraph_format(
                first,
                ParagraphFormat {
                    heading_level: std::num::NonZeroU32::new(1),
                    ..Default::default()
                },
            )?;
            tx.set_paragraph_properties(first, properties(vec![at(0..6, Bookmark("B1".into()))]))?;
            let second = tx.insert(Object::Paragraph("0:0:0:0:0".into()))?;
            tx.set_paragraph_properties(
                second,
                properties(vec![
                    at(0..1, field("SEQ EOC")),
                    at(2..3, field("REF B1")),
                    at(4..5, field("PAGEREF B1")),
                    at(6..7, field("PAGE")),
                    at(8..9, field("NUMPAGES")),
                ]),
            )
        })?;
        let second = snapshot.model().order()[1];
        let index = reference_index(snapshot.model()).unwrap();
        assert_eq!(index.outline[0].target.paragraph, first);
        let pages = BTreeMap::from([(first, 1), (second, 2)]);
        let updated = update_fields(
            &doc,
            &snapshot,
            &index.fields[..3],
            &FieldPages {
                total: 9,
                pages: &pages,
            },
            FieldUpdate::Rebuild,
        )
        .unwrap();
        assert_eq!(
            updated.model().object(second)?,
            &Object::Paragraph("1:形式:1:0:0".into())
        );
        let (file, doc) = Package::open(&file.encode(&updated)?)?;
        let loaded = doc.snapshot()?;
        let &[first, second] = loaded.model().order() else {
            panic!("{format:?}")
        };
        let index = reference_index(loaded.model()).unwrap();
        assert_eq!(index.fields.len(), 5);
        assert_eq!(index.destinations[&index.fields[1]].paragraph, first);
        let pages = BTreeMap::from([(first, 1), (second, 3)]);
        let updated = update_fields(
            &doc,
            &loaded,
            &index.fields[3..],
            &FieldPages {
                total: 12,
                pages: &pages,
            },
            FieldUpdate::Rebuild,
        )
        .unwrap();
        let (_, doc) = Package::open(&file.encode(&updated)?)?;
        let final_state = doc.snapshot()?;
        let paragraph = final_state.model().order()[1];
        assert_eq!(
            final_state.model().object(paragraph)?,
            &Object::Paragraph("1:形式:1:3:12".into())
        );
        assert_eq!(
            reference_index(final_state.model()).unwrap().fields.len(),
            5
        );
    }
    Ok(())
}
