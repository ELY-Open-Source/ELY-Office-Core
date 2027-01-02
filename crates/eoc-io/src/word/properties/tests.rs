mod complex;
mod language;

use eoc_model::{
    DiagnosticKind, Document, EditTarget, FormatLoss, LineSpacing, Location, ModelError, Object,
    ParagraphFlow,
};

use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::Package;

const MAIN: &str = "word/document.xml";

fn xml_document(class: Conformance, content: &str) -> String {
    let w = class.word();
    format!(r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>{content}</w:body></w:document>"#)
}

fn open(class: Conformance, source: String) -> Result<(Package, Document)> {
    let mut parts = crate::opc::unstyled(class)?;
    parts.set(MAIN, source)?;
    Package::open(&parts.encode()?)
}

fn heading(level: u32, alignment: Alignment) -> ParagraphFormat {
    ParagraphFormat {
        heading_level: NonZeroU32::new(level),
        alignment: Some(alignment),
    }
}

fn font(family: &str) -> Format {
    Format {
        font_family: Some(family.into()),
        ..Default::default()
    }
}

#[test]
fn only_direct_outline_and_alignment_apply_and_changes_preserve_unrelated_markup() -> Result<()> {
    let body = r#"<w:p x:k="A"><w:pPr><w:pStyle w:val="Heading9"/><w:jc x:k="1" w:val='left'/>
        <w:outlineLvl w:val='0' x:k="2"/><w:rPr><w:i/></w:rPr></w:pPr><w:r><w:t>1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:textDirection w:val="lrTb"/><w:rPr/></w:pPr></w:p>
        <w:p><w:pPr><w:jc w:val="both"/><w:outlineLvl w:val="9"/></w:pPr></w:p>
        <w:p><w:pPr><w:pPrChange><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:pPrChange></w:pPr></w:p>"#;
    for class in [Strict, Transitional] {
        let source = xml_document(class, body);
        let (package, doc) = open(class, source.clone())?;
        let before = doc.snapshot()?;
        let model = before.model();
        let ids = model.order();
        assert_eq!(
            model.paragraph_format(ids[0])?,
            heading(1, Alignment::Start)
        );
        assert_eq!(model.paragraph_format(ids[1])?, ParagraphFormat::default());
        assert_eq!(
            model.paragraph_format(ids[2])?,
            heading(0, Alignment::Justify)
        );
        assert_eq!(model.paragraph_format(ids[3])?, ParagraphFormat::default());
        let updated = doc.edit(before.version(), |tx| {
            tx.set_paragraph_format(ids[0], heading(9, Alignment::End))?;
            tx.set_paragraph_format(ids[1], heading(2, Alignment::Center))?;
            tx.set_paragraph_format(ids[2], ParagraphFormat::default())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&updated)?)?;
        let expected = source
            .replace("w:val='left'", "w:val='end'")
            .replace("w:val='0'", "w:val='8'")
            .replace(
                r#"<w:textDirection w:val="lrTb"/>"#,
                r#"<w:jc w:val="center"/><w:textDirection w:val="lrTb"/><w:outlineLvl w:val="1"/>"#,
            )
            .replace(r#"<w:jc w:val="both"/>"#, "");
        assert_eq!(copy.part(MAIN)?, expected.as_bytes());
        let snapshot = reopened.snapshot()?;
        let after = snapshot.model();
        for (&old, &new) in ids.iter().zip(after.order()) {
            assert_eq!(
                after.paragraph_format(new)?,
                updated.model().paragraph_format(old)?
            );
        }
        let restored = doc.undo(updated.version())?;
        let (original, _) = Package::open(&package.encode(&restored)?)?;
        assert_eq!(original.part(MAIN)?, source.as_bytes());
    }
    Ok(())
}

#[test]
fn partial_run_selection_keeps_entities_script_fonts_and_style_extensions() -> Result<()> {
    let original = r#"<w:rPr x:q="1"><w:rStyle w:val="U"/><w:rFonts w:ascii="A" w:hint="eastAsia"
        w:eastAsiaTheme="majorEastAsia" w:cstheme="minorBidi" x:k="2"/><w:b x:k="3"/>
        <w:color w:val="000000" w:themeColor="accent1" w:themeTint="A0" x:k="4"/>
        <w:u w:val="single"/></w:rPr>"#;
    let body = format!(
        r#"<w:p><w:r w:rsidR="00213213" x:k="0">{original}<w:t x:q='3'>&#x41;e&#x301;初&#38;</w:t></w:r>
        <w:r><w:t>0</w:t></w:r></w:p>"#
    );
    let end = "Ae\u{301}初".len();
    for class in [Strict, Transitional] {
        let w = class.word();
        let (package, doc) = open(class, xml_document(class, &body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let updated = doc.edit(before.version(), |tx| {
            tx.set_text_format(
                id,
                1..end,
                Format {
                    bold: Some(false),
                    italic: Some(true),
                    font_family: Some("B & C".into()),
                    font_size_hundredths_pt: NonZeroU32::new(1250),
                    color_rgb: Some([0, 165, 255]),
                    ..Default::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&updated)?)?;
        let source = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        let tree = xml::parse(source)?;
        let runs: Vec<_> = tree
            .descendants()
            .filter(|n| n.has_tag_name((w, "r")))
            .collect();
        assert_eq!(runs.len(), 4);
        for (index, value) in [(0, "&#x41;"), (2, "&#38;")] {
            assert_eq!(
                raw(runs[index]),
                format!(
                    r#"<w:r w:rsidR="00213213" x:k="0">{original}<w:t x:q='3'>{value}</w:t></w:r>"#,
                )
            );
        }
        assert_eq!(raw(runs[3]), "<w:r><w:t>0</w:t></w:r>");
        let selected = raw(runs[1]);
        assert!(selected.contains("<w:t x:q='3'>e&#x301;初</w:t>"));
        for item in [
            r#"w:hint="eastAsia""#,
            r#"<w:rStyle w:val="U"/>"#,
            r#"<w:u w:val="single"/>"#,
            r#"x:q="1""#,
            r#"x:k="2""#,
            r#"x:k="3""#,
            r#"x:k="4""#,
        ] {
            assert!(selected.contains(item));
        }
        for item in ["eastAsiaTheme", "cstheme", "themeColor", "themeTint"] {
            assert!(!selected.contains(item));
        }
        let pr = unique(runs[1], w, "rPr")?.ok_or(Error::InvalidXml)?;
        for (name, value) in [
            ("b", "0"),
            ("bCs", "0"),
            ("i", "1"),
            ("iCs", "1"),
            ("color", "00A5FF"),
            ("sz", "25"),
            ("szCs", "25"),
        ] {
            assert_eq!(
                unique(pr, w, name)?.and_then(|n| n.attribute((w, "val"))),
                Some(value)
            );
        }
        let fonts = unique(pr, w, "rFonts")?.ok_or(Error::InvalidXml)?;
        for key in ["ascii", "hAnsi", "eastAsia", "cs"] {
            assert_eq!(fonts.attribute((w, key)), Some("B & C"));
        }
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        let id = model.order()[0];
        assert_eq!(model_text(model, id)?, "Ae\u{301}初&0");
        let issues = snapshot.diagnostics(&Default::default())?;
        assert!(
            issues
                .iter()
                .any(|issue| issue.kind == DiagnosticKind::MissingFont
                    && issue.location
                        == Location::Text {
                            object: id,
                            bytes: 1..end,
                            family: "B & C".into()
                        })
        );
        let (unchanged, _) = Package::open(&copy.encode(&snapshot)?)?;
        assert_eq!(unchanged.part(MAIN)?, copy.part(MAIN)?);
    }
    Ok(())
}

#[test]
fn a_grapheme_split_across_runs_is_formatted_as_a_unit() -> Result<()> {
    let body =
        r#"<w:p><w:r><w:t>0e</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>&#x301;1</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        assert!(matches!(
            doc.edit(before.version(), |tx| tx.set_text_format(
                id,
                1..2,
                font("A")
            )),
            Err(ModelError::InvalidLocation)
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
        let updated = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, 1..4, font("B"))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&updated)?)?;
        let source = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        assert_eq!(source.matches(r#"w:ascii="B""#).count(), 2);
        assert!(source.contains("<w:r><w:t>0</w:t></w:r>"));
        assert!(source.contains("<w:i/></w:rPr><w:t>&#x301;</w:t>"));
        assert!(source.contains("<w:r><w:rPr><w:i/></w:rPr><w:t>1</w:t></w:r>"));
        let snapshot = reopened.snapshot()?;
        let issues = snapshot.diagnostics(&Default::default())?;
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].location,
            Location::Text {
                object: snapshot.model().order()[0],
                bytes: 1..4,
                family: "B".into(),
            }
        );
    }
    Ok(())
}

#[test]
fn text_replacement_precedes_new_font_ranges_and_heading_creation() -> Result<()> {
    let body = r#"<w:p><w:r><w:t>ab</w:t></w:r><w:r><w:rPr/><w:t>cd</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let edited = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(1..3, "新🙂")])?;
            tx.set_paragraph_format(id, heading(1, Alignment::Justify))?;
            tx.set_text_format(id, "a新".len().."a新🙂d".len(), font("B"))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let text = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        assert!(text.contains(r#"<w:pPr><w:jc w:val="both"/><w:outlineLvl w:val="0"/></w:pPr>"#));
        assert!(text.contains("<w:r><w:t>a新</w:t></w:r>"));
        assert_eq!(text.matches(r#"w:ascii="B""#).count(), 2);
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        let id = model.order()[0];
        assert_eq!(model_text(model, id)?, "a新🙂d");
        assert_eq!(model.paragraph_format(id)?, heading(1, Alignment::Justify));
        let issues = snapshot.diagnostics(&Default::default())?;
        assert!(issues.iter().any(|issue| matches!(&issue.location,
            Location::Text { family, bytes, .. } if family.as_ref() == "B" && bytes.start == "a新".len()
        )));
    }
    Ok(())
}

#[test]
fn exposed_spaces_new_paragraphs_and_default_namespaces_roundtrip() -> Result<()> {
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = format!(
            r#"<document xmlns="{w}" xmlns:w="urn:x"><body><p><r><t>  a&#32;b </t><t>c</t></r></p><p/></body></document>"#
        );
        let (package, doc) = open(class, source)?;
        let before = doc.snapshot()?;
        let ids = before.model().order();
        let edited = doc.edit(before.version(), |tx| {
            tx.set_text_format(ids[0], 0..2, font("A"))?;
            tx.set_text_format(ids[0], 2..3, font("B"))?;
            tx.set_paragraph_format(ids[1], heading(2, Alignment::Start))?;
            let id = tx.insert(Object::Paragraph("1".into()))?;
            tx.set_text_format(id, 0..1, font("C"))?;
            tx.set_paragraph_format(id, heading(3, Alignment::End))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let output = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        assert!(output.contains(r#"<t xml:space="preserve">a&#32;</t>"#));
        assert!(output.contains("<t>  </t>"));
        assert!(output.contains("<t>b </t>"));
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        let ids = model.order();
        assert_eq!(model_text(model, ids[0])?, "a bc");
        assert_eq!(
            model.paragraph_format(ids[1])?,
            heading(2, Alignment::Start)
        );
        assert_eq!(model.paragraph_format(ids[2])?, heading(3, Alignment::End));
        assert_eq!(model_text(model, ids[2])?, "1");
        let issues = snapshot.diagnostics(&Default::default())?;
        for (id, bytes, name) in [
            (ids[0], 0..2, "A"),
            (ids[0], 2..3, "B"),
            (ids[2], 0..1, "C"),
        ] {
            assert!(issues.iter().any(|issue| issue.location
                == Location::Text {
                    object: id,
                    bytes: bytes.clone(),
                    family: name.into(),
                }));
        }
    }
    Ok(())
}

#[test]
fn unchanged_effective_properties_do_not_split_or_rewrite_runs() -> Result<()> {
    let body = r#"<w:p><w:pPr><w:jc w:val='right'/><w:outlineLvl w:val="02"/></w:pPr>
        <w:r><w:rPr><w:b/><w:bCs w:val="true"/><w:color w:val="aabbcc"/></w:rPr>
        <w:t>1&#50;3</w:t></w:r></w:p>"#;
    let source = xml_document(Strict, body);
    let (package, doc) = open(Strict, source.clone())?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let updated = doc.edit(before.version(), |tx| {
        tx.set_paragraph_format(id, heading(3, Alignment::End))?;
        tx.set_text_format(
            id,
            1..2,
            Format {
                bold: Some(true),
                color_rgb: Some([0xaa, 0xbb, 0xcc]),
                ..Default::default()
            },
        )
    })?;
    let (copy, _) = Package::open(&package.encode(&updated)?)?;
    assert_eq!(copy.part(MAIN)?, source.as_bytes());
    Ok(())
}

#[test]
fn format_inside_a_run_keeps_its_page_break() -> Result<()> {
    let original = xml_document(
        Strict,
        r#"<w:p><w:r><w:t>123</w:t><w:br w:type="page"/></w:r></w:p>"#,
    );
    let (package, doc) = open(Strict, original)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let edited = doc.edit(before.version(), |tx| {
        tx.set_text_format(id, 1..2, font("A"))
    })?;
    let (next, reopened) = Package::open(&package.encode(&edited)?)?;
    let snapshot = reopened.snapshot()?;
    let id = snapshot.model().order()[0];
    assert_eq!(
        snapshot.model().paragraph_properties(id)?.breaks,
        [(3, eoc_model::Break::Page)]
    );
    assert_eq!(model_text(snapshot.model(), id)?, "123\n");
    assert!(
        std::str::from_utf8(next.part(MAIN)?)
            .unwrap()
            .contains(r#"w:ascii="A""#)
    );
    Ok(())
}

#[test]
fn incomplete_format_revision_prevents_a_format_patch_before_encoding() -> Result<()> {
    let source = xml_document(
        Strict,
        "<w:p><w:r><w:rPr><w:rPrChange/></w:rPr><w:t>123</w:t></w:r></w:p>",
    );
    let (package, doc) = open(Strict, source.clone())?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let result = doc.edit(before.version(), |tx| {
        tx.set_text_format(id, 1..2, font("A"))
    });
    assert!(
        matches!(result,Err(ModelError::Restricted{object:Some(at),reason:DiagnosticKind::UnsupportedObject,..}) if at==id)
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    let (copy, _) = Package::open(&package.encode(&before)?)?;
    assert_eq!(copy.part(MAIN)?, source.as_bytes());
    Ok(())
}

#[test]
fn ambiguous_runs_and_unrepresentable_values_refuse_encoding_and_undo_cleanly() -> Result<()> {
    for content in [
        r#"<w:r><w:rPr><w:rFonts/><w:rFonts/></w:rPr><w:t>123</w:t></w:r>"#,
        r#"<w:r><w:t>1<!--2-->23</w:t></w:r>"#,
        r#"<w:r x:id="1"><w:t>123</w:t></w:r>"#,
        r#"<w:r><w:t>123</w:t><w:br w:type="page" x:id="1"/></w:r>"#,
    ] {
        let source = xml_document(Strict, &format!("<w:p>{content}</w:p>"));
        let (package, doc) = open(Strict, source.clone())?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let updated = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, 1..2, font("A"))
        })?;
        assert_eq!(package.encode(&updated), Err(Error::Unrepresentable));
        let restored = doc.undo(updated.version())?;
        let (copy, _) = Package::open(&package.encode(&restored)?)?;
        assert_eq!(copy.part(MAIN)?, source.as_bytes());
    }
    // A run can be divided inside of a smart tag.
    let tagged = "<w:p><w:smartTag><w:r><w:t>123</w:t></w:r></w:smartTag></w:p>";
    let (package, doc) = open(Strict, xml_document(Strict, tagged))?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let updated = doc.edit(before.version(), |tx| {
        tx.set_text_format(id, 1..2, font("A"))
    })?;
    let (_, again) = Package::open(&package.encode(&updated)?)?;
    let again = again.snapshot()?;
    assert_eq!(
        again.model().text_formats(again.model().order()[0])?,
        updated.model().text_formats(id)?
    );
    let source = xml_document(Transitional, "<w:p><w:r><w:t>1</w:t></w:r></w:p>");
    let (_, doc) = open(Transitional, source)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let updated = doc.edit(before.version(), |tx| {
        tx.set_paragraph_format(id, heading(10, Alignment::Center))
    });
    assert_eq!(updated.err(), Some(FormatLoss::HeadingLevel.into()));
    let updated = doc.edit(before.version(), |tx| {
        tx.set_text_format(
            id,
            0..1,
            Format {
                font_size_hundredths_pt: NonZeroU32::new(1225),
                ..Default::default()
            },
        )
    });
    assert_eq!(updated.err(), Some(FormatLoss::FontSize.into()));
    assert_eq!(doc.snapshot()?.version(), before.version());
    Ok(())
}

/// Word stores what a theme color comes to with its tint or shade. The binding stays when something else changes.
#[test]
fn text_in_a_shaded_theme_color_has_the_color_that_is_stored_with_it() -> Result<()> {
    let binding = r#"<w:color w:val="0F4761" w:themeColor="accent1" w:themeShade="BF"/>"#;
    let body = format!(r#"<w:p><w:r><w:rPr>{binding}</w:rPr><w:t>ab</w:t></w:r></w:p>"#);
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, &body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let formats = before.model().text_formats(id)?;
        assert_eq!(formats[0].format.color_rgb, Some([0x0f, 0x47, 0x61]));
        let updated = doc.edit(before.version(), |tx| {
            let bold = Format {
                bold: Some(true),
                ..Default::default()
            };
            tx.set_text_format(id, 0..2, bold)
        })?;
        let (copy, _) = Package::open(&package.encode(&updated)?)?;
        let source = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        assert!(source.contains(binding));
    }
    Ok(())
}

#[test]
fn the_direction_of_a_run_is_read_kept_and_written() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:rtl/></w:rPr><w:t>ab</w:t></w:r><w:r><w:rPr><w:rtl w:val="0"/></w:rPr><w:t>cd</w:t></w:r><w:r><w:t>ef</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let stated = |snapshot: &eoc_model::Snapshot| -> Result<Vec<_>> {
            let formats = snapshot.model().text_formats(id)?;
            Ok(formats
                .iter()
                .map(|run| (run.bytes.clone(), run.format.rtl))
                .collect())
        };
        assert_eq!(stated(&before)?, [(0..2, Some(true)), (2..4, Some(false))]);
        let updated = doc.edit(before.version(), |tx| {
            let turned = Format {
                rtl: Some(true),
                ..Default::default()
            };
            tx.set_text_format(id, 4..6, turned)
        })?;
        let (copy, again) = Package::open(&package.encode(&updated)?)?;
        let source = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        assert!(source.contains("<w:rPr><w:rtl/></w:rPr>"));
        assert!(source.contains(r#"<w:rPr><w:rtl w:val="0"/></w:rPr>"#));
        let again = again.snapshot()?;
        let formats = again.model().text_formats(again.model().order()[0])?;
        assert_eq!(formats.last().and_then(|run| run.format.rtl), Some(true));
    }
    Ok(())
}

/// Word 16.0.20625.20254, twelve fonts with Hebrew and Arabic text: without a name for complex scripts
/// these runs are in Times New Roman, whatever their other fonts are.
#[test]
fn a_complex_run_that_names_no_font_is_in_times_new_roman() -> Result<()> {
    for (run, font) in [
        ("", "Consolas"),
        ("<w:rtl/>", "Times New Roman"),
        ("<w:cs/>", "Times New Roman"),
    ] {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas"/>{run}</w:rPr><w:t>אב</w:t></w:r></w:p>"#
        );
        let (_, doc) = open(Transitional, xml_document(Transitional, &body))?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let target = eoc_model::EditTarget::Object(model.order()[0]);
        let formats = model.layout_formats(target)?;
        assert_eq!(formats.len(), 1, "{run}");
        assert_eq!(
            formats[0].format.font_family.as_deref(),
            Some(font),
            "{run}"
        );
    }
    Ok(())
}

/// Word 16.0.20625.20254 has a second font, size, weight and slant for `w:cs` and `w:rtl`.
#[test]
fn runs_take_the_set_of_properties_that_word_takes() -> Result<()> {
    const ANSWERS: &str = include_str!("../../../../../tests/word/runs/scripts.tsv");
    let mut seen = 0;
    for line in ANSWERS.lines().skip(2) {
        let fields: Vec<_> = line.split('\t').collect();
        let &[paragraph, run, look, text, parts] = fields.as_slice() else {
            panic!("{line}");
        };
        let bidi = if paragraph == "bidi" {
            "<w:pPr><w:bidi/></w:pPr>"
        } else {
            ""
        };
        let run = match run {
            "-" => "",
            "rtl" => "<w:rtl/>",
            "cs" => "<w:cs/>",
            "cs rtl" => "<w:cs/><w:rtl/>",
            "rtl=0" => r#"<w:rtl w:val="0"/>"#,
            _ => panic!("{line}"),
        };
        let look = match look {
            "-" => "",
            "b i" => "<w:b/><w:i/>",
            "bCs iCs" => "<w:bCs/><w:iCs/>",
            _ => panic!("{line}"),
        };
        let fonts =
            r#"w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas" w:cs="Courier New""#;
        let body = format!(
            r#"<w:p>{bidi}<w:r><w:rPr><w:rFonts {fonts}/>{look}<w:sz w:val="20"/><w:szCs w:val="32"/>{run}</w:rPr><w:t>{text}</w:t></w:r></w:p>"#
        );
        let (_, doc) = open(Transitional, xml_document(Transitional, &body))?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let id = model.order()[0];
        let formats = model.layout_formats(eoc_model::EditTarget::Object(id))?;
        let mut ours = Vec::new();
        for (at, sign) in text.char_indices().filter(|(_, sign)| *sign != ' ') {
            let format = formats.iter().find(|part| part.bytes.contains(&at));
            let format = &format.unwrap().format;
            let set = match format.font_family.as_deref() {
                Some("Consolas") => "normal",
                Some("Courier New") => "complex",
                other => panic!("{line} {other:?}"),
            };
            let size = format.font_size_hundredths_pt.unwrap().get() / 100;
            let style = match [format.bold, format.italic].map(|value| value == Some(true)) {
                [true, true] => "bi",
                [true, false] => "b",
                [false, true] => "i",
                [false, false] => "-",
            };
            ours.push((sign, set, size.to_string(), style));
        }
        // The order of the letters is a matter of the layout.
        let mut word = Vec::new();
        for part in parts.split(' ') {
            let fields: Vec<_> = part.split('|').collect();
            let &[signs, set, size, style] = fields.as_slice() else {
                panic!("{line}");
            };
            word.extend(signs.chars().map(|c| (c, set, size.to_owned(), style)));
        }
        ours.sort_unstable();
        word.sort_unstable();
        assert_eq!(ours.len(), word.len(), "{line}");
        for (ours, word) in ours.iter().zip(&word) {
            let font = word.1 == "other" || ours.1 == word.1;
            assert!(
                font && (&ours.2, ours.3) == (&word.2, word.3),
                "{line} {ours:?}"
            );
        }
        seen += 1;
    }
    assert_eq!(seen, 380);
    Ok(())
}

#[test]
fn an_edit_of_a_right_to_left_run_is_kept_in_both_sets() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:b/><w:sz w:val="20"/><w:szCs w:val="32"/><w:rtl/></w:rPr><w:t>אב</w:t></w:r></w:p>"#;
    let (package, doc) = open(Transitional, xml_document(Transitional, body))?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let format = before.model().text_formats(id)?[0].format.clone();
    assert_eq!(format.font_size_hundredths_pt, NonZeroU32::new(1600));
    assert_eq!(format.bold, None);
    let change = Format {
        bold: Some(true),
        italic: Some(true),
        font_size_hundredths_pt: NonZeroU32::new(1200),
        ..Format::default()
    };
    let edited = doc.edit(before.version(), |tx| tx.set_text_format(id, 0..4, change))?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
    for item in [
        "<w:bCs",
        "<w:iCs",
        r#"<w:sz w:val="24"/>"#,
        r#"<w:szCs w:val="24"/>"#,
    ] {
        assert!(source.contains(item), "{item} {source}");
    }
    let snapshot = reopened.snapshot()?;
    let format = &snapshot.model().text_formats(snapshot.model().order()[0])?[0].format;
    assert_eq!((format.bold, format.italic), (Some(true), Some(true)));
    assert_eq!(format.font_size_hundredths_pt, NonZeroU32::new(1200));
    Ok(())
}

/// Word 16.0.20625, asked with 20 kinds of styles.xml: only the missing element brings its own spacing.
#[test]
fn a_file_without_paragraph_defaults_has_the_spacing_of_word() -> Result<()> {
    let own = ParagraphFlow {
        after: Some(160),
        line: Some(LineSpacing::Auto(278)),
        ..ParagraphFlow::default()
    };
    let stated = ParagraphFlow {
        after: Some(100),
        ..ParagraphFlow::default()
    };
    let normal = r#"<w:style w:type="paragraph" w:default="1" w:styleId="N"><w:name w:val="Normal"/></w:style>"#;
    let size = r#"<w:rPrDefault><w:rPr><w:sz w:val="20"/></w:rPr></w:rPrDefault>"#;
    for class in [Strict, Transitional] {
        for (defaults, flow) in [
            (None, own.clone()),
            (Some(String::new()), own.clone()),
            (Some(normal.to_owned()), own.clone()),
            (Some(format!("<w:docDefaults>{size}</w:docDefaults>{normal}")), own.clone()),
            (
                Some("<w:docDefaults><w:pPrDefault/></w:docDefaults>".to_owned()),
                ParagraphFlow::default(),
            ),
            (
                Some(format!("<w:docDefaults>{size}<w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>")),
                ParagraphFlow::default(),
            ),
            (
                Some(r#"<w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:after="100"/></w:pPr></w:pPrDefault></w:docDefaults>"#.to_owned()),
                stated.clone(),
            ),
        ] {
            let mut parts = crate::opc::unstyled(class)?;
            if let Some(defaults) = &defaults {
                let base = parts.clone();
                let sheet = format!(r#"<w:styles xmlns:w="{}">{defaults}</w:styles>"#, class.word());
                crate::opc::attach_word_xml(&crate::opc::Opc::open(&base)?, &mut parts, "styles", sheet)?;
            }
            let (package, doc) = Package::open(&parts.encode()?)?;
            let snapshot = doc.snapshot()?;
            let model = snapshot.model();
            assert_eq!(model.word_settings().default_flow, flow, "{defaults:?}");
            let edited = doc.edit(snapshot.version(), |tx| {
                tx.replace(model.order()[0], Object::Paragraph("1".into()))
            })?;
            let (_, again) = Package::open(&package.encode(&edited)?)?;
            assert_eq!(again.snapshot()?.model().word_settings().default_flow, flow);
        }
    }
    Ok(())
}

#[test]
fn signs_of_emphasis_are_read_changed_and_saved() -> Result<()> {
    use eoc_model::Emphasis;
    let all = [
        ("dot", Emphasis::Dot),
        ("comma", Emphasis::Comma),
        ("circle", Emphasis::Circle),
        ("underDot", Emphasis::UnderDot),
        ("none", Emphasis::None),
    ];
    for class in [Strict, Transitional] {
        for (index, (name, emphasis)) in all.into_iter().enumerate() {
            let body = format!(
                r#"<w:p><w:r><w:rPr><w:b/><w:em x:k="1" w:val="{name}"/></w:rPr><w:t>12</w:t></w:r></w:p>"#
            );
            let (package, doc) = open(class, xml_document(class, &body))?;
            let before = doc.snapshot()?;
            let id = before.model().order()[0];
            let stated = |model: &Model, id| -> Result<Vec<_>> {
                let runs = model.layout_formats(EditTarget::Object(id))?;
                Ok(runs.into_iter().map(|run| run.format.emphasis).collect())
            };
            assert_eq!(stated(before.model(), id)?, [Some(emphasis)]);
            assert_eq!(before.model().diagnostics().count(), 0);
            let (next, wanted) = all[(index + 1) % all.len()];
            let changed = doc.edit(before.version(), |tx| {
                let format = Format {
                    emphasis: Some(wanted),
                    ..Format::default()
                };
                tx.set_text_format(id, 0..2, format)
            })?;
            let (saved, again) = Package::open(&package.encode(&changed)?)?;
            let xml = std::str::from_utf8(saved.part(MAIN)?).unwrap();
            assert!(
                xml.contains(&format!(r#"<w:em x:k="1" w:val="{next}"/>"#)),
                "{xml}"
            );
            let again = again.snapshot()?;
            let id = again.model().order()[0];
            assert_eq!(stated(again.model(), id)?, [Some(wanted)]);
        }
    }
    Ok(())
}

#[test]
fn ligatures_are_read_changed_and_saved_in_the_namespace_of_word_2010() -> Result<()> {
    use eoc_model::Ligatures;
    let kinds = |standard, contextual, historical, discretional| Ligatures {
        standard,
        contextual,
        historical,
        discretional,
    };
    let all = [
        ("none", kinds(false, false, false, false)),
        ("standardContextual", kinds(true, true, false, false)),
        ("historicalDiscretional", kinds(false, false, true, true)),
        (
            "standardContextualHistorical",
            kinds(true, true, true, false),
        ),
        ("all", kinds(true, true, true, true)),
    ];
    for (index, (name, value)) in all.into_iter().enumerate() {
        // The first text states it, the second has nothing, not even the namespace.
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:b/><v:ligatures xmlns:v="{W14}" v:val="{name}"/></w:rPr><w:t>12</w:t></w:r><w:r><w:t>34</w:t></w:r></w:p>"#
        );
        let (package, doc) = open(Transitional, xml_document(Transitional, &body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let stated = |model: &Model, id, at: usize| -> Result<Option<Ligatures>> {
            let runs = model.layout_formats(EditTarget::Object(id))?;
            let found = runs.iter().find(|run| run.bytes.contains(&at));
            Ok(found.and_then(|run| run.format.ligatures))
        };
        assert_eq!(stated(before.model(), id, 0)?, Some(value));
        assert_eq!(stated(before.model(), id, 2)?, None);
        let (next, wanted) = all[(index + 1) % all.len()];
        let changed = doc.edit(before.version(), |tx| {
            let format = Format {
                ligatures: Some(wanted),
                ..Format::default()
            };
            tx.set_text_format(id, 0..4, format)
        })?;
        let (saved, again) = Package::open(&package.encode(&changed)?)?;
        let source = std::str::from_utf8(saved.part(MAIN)?).unwrap();
        let tree = xml::parse(source)?;
        let written: Vec<_> = tree
            .descendants()
            .filter(|node| node.has_tag_name((W14, "ligatures")))
            .map(|node| node.attribute((W14, "val")))
            .collect();
        assert_eq!(written, [Some(next); 2], "{source}");
        let again = again.snapshot()?;
        let id = again.model().order()[0];
        for at in [0, 2] {
            assert_eq!(stated(again.model(), id, at)?, Some(wanted));
        }
    }
    Ok(())
}
