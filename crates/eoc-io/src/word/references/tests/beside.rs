//! Text typed beside fields, links, bookmarks and markup that is only kept. The results are what Word 16.0.20625 saves after the same edit.
use super::*;
use eoc_model::{DiagnosticKind, EditTarget, KeptMarkup, ModelError, Snapshot};

const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
const TYPED: &str = r#"<w:r><w:t xml:space="preserve">1</w:t></w:r>"#;
const CHECKBOX: &str = r#"<w:sdt><w:sdtPr><w:alias w:val="A"/><w:id w:val="8"/><x:checkbox><x:checked x:val="1"/></x:checkbox></w:sdtPr><w:sdtContent><w:r><w:t>☒</w:t></w:r></w:sdtContent></w:sdt>"#;

fn code(instruction: &str) -> String {
    format!(r#"<w:r><w:instrText xml:space="preserve">{instruction}</w:instrText></w:r>"#)
}

fn run(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn kept(bytes: Range<usize>, kind: KeptMarkup) -> TextReference {
    entry(bytes, ReferenceKind::Kept(kind))
}

fn restricted(id: ObjectId) -> ModelError {
    ModelError::Restricted {
        object: Some(id),
        level: Capability::Preserve,
        reason: DiagnosticKind::UnsupportedObject,
    }
}

fn open(class: Conformance, body: &str) -> Result<(Package, eoc_model::Document)> {
    Package::open(&fixture(class, body)?.encode()?)
}

fn replace(
    doc: &eoc_model::Document,
    base: &Snapshot,
    id: ObjectId,
    bytes: Range<usize>,
    value: &str,
) -> std::result::Result<Snapshot, ModelError> {
    doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(bytes, value)])
    })
}

/// Types at a byte of one paragraph, saves, compares with Word's markup and takes the edit back.
fn types(body: &str, index: usize, at: usize, place: &str, expected: &str) -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, body)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[index];
        let edited = replace(&doc, &base, id, at..at, "1")?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let source = markup(&package, MAIN)?;
        assert_eq!(source.matches(place).count(), 1, "{place}");
        assert_eq!(markup(&copy, MAIN)?, source.replace(place, expected));
        let again = reopened.snapshot()?;
        let new = again.model().order()[index];
        assert_eq!(
            model_text(again.model(), new)?,
            model_text(edited.model(), id)?
        );
        assert_eq!(
            again.model().paragraph_properties(new)?.references,
            edited.model().paragraph_properties(id)?.references
        );
        let undone = doc.undo(edited.version())?;
        let (restored, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(package.part(MAIN)?, restored.part(MAIN)?);
    }
    Ok(())
}

#[test]
fn text_goes_behind_a_field_with_an_unknown_instruction_and_no_result() -> Result<()> {
    let field_xml = format!("{BEGIN}{}{END}", code(" DOCPROPERTY Title "));
    let body = format!("<w:p>{}{field_xml}</w:p>", run("A: "));
    types(&body, 0, 3, &field_xml, &format!("{field_xml}{TYPED}"))?;
    let (_, doc) = open(Transitional, &body)?;
    let base = doc.snapshot()?;
    assert_refs(
        base.model(),
        0,
        "A: ",
        &[entry(3..3, field(" DOCPROPERTY Title "))],
    )?;
    let issue = base.model().diagnostics().next().unwrap();
    assert_eq!(
        (issue.kind, issue.level),
        (DiagnosticKind::UnsupportedObject, Capability::Editable)
    );
    Ok(())
}

#[test]
fn text_goes_behind_the_last_field_of_an_entry_in_a_list_that_is_not_understood() -> Result<()> {
    let page = format!(
        "{BEGIN}{}{SEPARATE}{}{END}",
        code(r" PAGEREF _A \h "),
        run("4")
    );
    let first = format!(
        "<w:p>{BEGIN}{}{SEPARATE}{}</w:p>",
        code(r#" TOC \h \c "Table" "#),
        run("A")
    );
    let entry_xml = format!("{}<w:r><w:tab/></w:r>{page}</w:p>", run("B"));
    let body = format!("{first}<w:p>{entry_xml}<w:p>{END}</w:p>");
    let expected = entry_xml.replace("</w:p>", &format!("{TYPED}</w:p>"));
    types(&body, 1, 3, &entry_xml, &expected)?;
    let (_, doc) = open(Transitional, &body)?;
    let base = doc.snapshot()?;
    assert_refs(base.model(), 0, "A", &[kept(0..0, KeptMarkup::FieldStart)])?;
    assert_refs(
        base.model(),
        1,
        "B\t4",
        &[entry(2..3, field(r" PAGEREF _A \h "))],
    )?;
    assert_refs(base.model(), 2, "", &[kept(0..0, KeptMarkup::FieldEnd)])
}

#[test]
fn text_goes_behind_the_end_of_a_field_from_an_earlier_paragraph() -> Result<()> {
    let first = format!(
        "<w:p>{BEGIN}{}{SEPARATE}{}</w:p>",
        code(" REF A "),
        run("A")
    );
    let last = run("B");
    let body = format!("{first}<w:p>{END}{last}</w:p>");
    let typed = r#"<w:r><w:t xml:space="preserve">B1</w:t></w:r>"#;
    types(&body, 1, 1, &last, typed)
}

#[test]
fn text_goes_behind_a_control_of_an_unknown_kind() -> Result<()> {
    let body = format!("<w:p>{}{CHECKBOX}</w:p>", run("A "));
    types(&body, 0, 5, CHECKBOX, &format!("{CHECKBOX}{TYPED}"))?;
    let (_, doc) = open(Transitional, &body)?;
    let base = doc.snapshot()?;
    assert_refs(base.model(), 0, "A ☒", &[kept(2..5, KeptMarkup::Control)])
}

#[test]
fn a_list_or_a_date_picker_takes_no_typed_text() -> Result<()> {
    let item = r#"<w:listItem w:displayText="B" w:value="b"/>"#;
    for kind in [
        format!("<w:dropDownList>{item}</w:dropDownList>"),
        format!("<w:comboBox>{item}</w:comboBox>"),
        r#"<w:date w:fullDate="2026-01-01T00:00:00Z"><w:dateFormat w:val="yyyy"/></w:date>"#.into(),
    ] {
        let control = format!(
            r#"<w:sdt><w:sdtPr><w:tag w:val="T"/><w:id w:val="8"/>{kind}</w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>"#,
            run("B")
        );
        let body = format!("<w:p>{}{control}</w:p>", run("A"));
        types(&body, 0, 2, &control, &format!("{control}{TYPED}"))?;
    }
    Ok(())
}

#[test]
fn text_beside_a_known_field_stays_out_of_its_result() -> Result<()> {
    let page = format!("{BEGIN}{}{SEPARATE}{}{END}", code(" PAGE "), run("7"));
    let body = format!("<w:p>{page}{}</w:p>", run(" of 9"));
    types(&body, 0, 1, &page, &format!("{page}{TYPED}"))?;
    types(&body, 0, 0, &page, &format!("{TYPED}{page}"))
}

#[test]
fn text_behind_markup_takes_the_format_that_word_gives_it() -> Result<()> {
    let bold = |text: &str| {
        format!(r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
    };
    let field_xml = format!("{BEGIN}{}{SEPARATE}{}{END}", code(" PAGE "), run("7"));
    let body = format!("<w:p>{}{field_xml}</w:p>", bold("A "));
    types(&body, 0, 3, &field_xml, &format!("{field_xml}{TYPED}"))?;
    let marked = field_xml.replace("<w:r>", "<w:r><w:rPr><w:b/></w:rPr>");
    let body = format!("<w:p>{}{marked}</w:p>", run("A "));
    types(&body, 0, 3, &marked, &format!("{marked}{}", bold("1")))?;
    let body = format!("<w:p>{}{CHECKBOX}</w:p>", bold("A "));
    types(&body, 0, 5, CHECKBOX, &format!("{CHECKBOX}{TYPED}"))
}

#[test]
fn text_typed_behind_a_note_mark_leaves_it_in_front_and_is_not_raised() -> Result<()> {
    let mark = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="2"/></w:r>"#;
    let bold = r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">A</w:t></w:r>"#;
    for class in [Strict, Transitional] {
        let (w, r) = (class.word(), class.rel());
        let mut parts = fixture(class, &format!("<w:p>{bold}{mark}</w:p>"))?;
        parts.add(RELS, format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="f" Type="{r}/footnotes" Target="footnotes.xml"/></Relationships>"#
        ))?;
        parts.add("word/footnotes.xml", format!(
            r#"<w:footnotes xmlns:w="{w}"><w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>N</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        ))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let edited = replace(&doc, &base, id, 1..1, "1")?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let typed = bold.replace(">A<", ">1<");
        assert_eq!(
            markup(&copy, MAIN)?,
            markup(&package, MAIN)?.replace(mark, &format!("{mark}{typed}"))
        );
        let again = reopened.snapshot()?;
        let new = again.model().order()[0];
        assert_eq!(
            again.model().paragraph_properties(new)?.references,
            edited.model().paragraph_properties(id)?.references
        );
    }
    Ok(())
}

#[test]
fn text_behind_a_field_stays_out_of_it_in_odt_as_well() -> Result<()> {
    let (package, doc) = Package::create(FileFormat::Odt(crate::OdfVersion::V1_4))?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let mut props = base.model().paragraph_properties(id)?.clone();
    props.references = vec![entry(1..2, field("PAGE"))];
    let first = doc.edit(base.version(), |tx| {
        tx.replace(id, Object::Paragraph("A7".into()))?;
        tx.set_paragraph_properties(id, props)
    })?;
    let (package, doc) = Package::open(&package.encode(&first)?)?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let edited = replace(&doc, &base, id, 2..2, "1")?;
    let (_, reopened) = Package::open(&package.encode(&edited)?)?;
    let again = reopened.snapshot()?;
    assert_eq!(model_text(again.model(), again.model().order()[0])?, "A71");
    let found = &again
        .model()
        .paragraph_properties(again.model().order()[0])?
        .references;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].bytes, 1..2);
    Ok(())
}

#[test]
fn an_edit_that_hits_kept_markup_is_refused_and_changes_nothing() -> Result<()> {
    let first = format!(
        "{}{BEGIN}{}{SEPARATE}{}",
        run("AB"),
        code(" REF A "),
        run("CD")
    );
    let body = format!(
        "<w:p>{first}</w:p><w:p>{}{END}{}</w:p><w:p>{}{CHECKBOX}{}</w:p>",
        run("EF"),
        run("GH"),
        run("I"),
        run("J")
    );
    let (package, doc) = open(Transitional, &body)?;
    let base = doc.snapshot()?;
    let ids = base.model().order();
    for (id, bytes, value) in [
        (ids[0], 1..3, ""),
        (ids[1], 1..3, "x"),
        (ids[2], 1..4, ""),
        (ids[2], 0..5, "x"),
    ] {
        assert_eq!(
            replace(&doc, &base, id, bytes, value).err(),
            Some(restricted(id))
        );
    }
    for id in [ids[0], ids[1]] {
        let removed = doc.edit(base.version(), |tx| tx.remove(id).map(drop));
        assert_eq!(removed.err(), Some(restricted(id)));
        let moved = doc.edit(base.version(), |tx| tx.move_to(id, 2));
        assert!(matches!(moved, Err(ModelError::Restricted { .. })));
    }
    assert_eq!(doc.snapshot()?.version(), base.version());
    // Both ends of the field go together.
    let edited = doc.edit(base.version(), |tx| {
        tx.remove(ids[0])?;
        tx.remove(ids[1]).map(drop)
    })?;
    let (copy, _) = Package::open(&package.encode(&edited)?)?;
    let xml = markup(&copy, MAIN)?;
    assert!(!xml.contains("fldChar") && xml.contains(CHECKBOX));
    Ok(())
}

/// A run of one letter whose only format is the named element.
fn styled(text: &str, format: &str) -> String {
    format!("<w:r><w:rPr><w:{format}/></w:rPr><w:t>{text}</w:t></w:r>")
}

fn typed(format: &str) -> String {
    let inner = r#"<w:t xml:space="preserve">1</w:t>"#;
    if format.is_empty() {
        format!("<w:r>{inner}</w:r>")
    } else {
        format!("<w:r><w:rPr><w:{format}/></w:rPr>{inner}</w:r>")
    }
}

const OPEN: &str = r#"<w:bookmarkStart w:id="5" w:name="K"/>"#;
const CLOSE: &str = r#"<w:bookmarkEnd w:id="5"/>"#;

fn link(inner: &str) -> String {
    format!(r#"<w:hyperlink w:anchor="K">{inner}</w:hyperlink>"#)
}

#[test]
fn text_typed_at_the_end_of_a_link_or_bookmark_stands_behind_it() -> Result<()> {
    let (a, b, c) = (styled("A", "b"), styled("B", "i"), styled("C", "strike"));
    let marked = format!("{OPEN}{b}{CLOSE}");
    let case = |left: &str, format: &str, right: &str, at: usize| {
        let body = format!("<w:p>{left}{right}</w:p>");
        let whole = format!("{left}{right}");
        let expected = format!("{left}{}{right}", typed(format));
        types(&body, 0, at, &whole, &expected).inspect_err(|_| eprintln!("at {at} of {body}"))
    };
    let linked = link(&b);
    case(&format!("{a}{linked}"), "", "", 2)?;
    case(&format!("{a}{linked}"), "", &c, 2)?;
    case("", "", &format!("{linked}{c}"), 0)?;
    case(&format!("{a}{marked}"), "i", "", 2)?;
    case(&format!("{a}{marked}"), "i", &c, 2)?;
    // At its start the text goes into a bookmark, and always behind an empty one.
    case(&format!("{a}{OPEN}"), "b", &format!("{b}{CLOSE}{c}"), 1)?;
    case(&format!("{a}{OPEN}{CLOSE}"), "b", "", 1)?;
    case(&format!("{a}{OPEN}{CLOSE}"), "b", &c, 1)?;
    // One around the other ends as a whole.
    case(&format!("{a}{}", link(&marked)), "", &c, 2)?;
    case(&format!("{a}{OPEN}{linked}{CLOSE}"), "", &c, 2)?;
    // Between two links it belongs to neither.
    case(&link(&a), "", &format!("{linked}{c}"), 1)
}

#[test]
fn text_typed_behind_a_link_with_a_field_in_it_can_be_saved() -> Result<()> {
    let page = format!(
        "{BEGIN}{}{SEPARATE}{}{END}",
        code(" PAGE "),
        styled("4", "i")
    );
    let linked = link(&format!("{}{page}", styled("B", "i")));
    let whole = format!("{}{linked}", styled("A", "b"));
    let expected = format!("{whole}{}", typed(""));
    types(&format!("<w:p>{whole}</w:p>"), 0, 3, &whole, &expected)
}

#[test]
fn text_typed_at_the_end_of_a_control_goes_into_it_and_the_bookmark_around_it() -> Result<()> {
    let control = format!(
        r#"<w:sdt><w:sdtPr><w:tag w:val="T"/><w:id w:val="8"/><w:text/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>"#,
        styled("B", "i")
    );
    let (package, doc) = open(Transitional, &format!("<w:p>{OPEN}{control}{CLOSE}</w:p>"))?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let edited = replace(&doc, &base, id, 1..1, "1")?;
    let (_, reopened) = Package::open(&package.encode(&edited)?)?;
    let again = reopened.snapshot()?;
    for (model, id) in [
        (edited.model(), id),
        (again.model(), again.model().order()[0]),
    ] {
        let properties = model.paragraph_properties(id)?;
        assert_eq!(properties.controls[0].bytes, 0..2);
        assert_eq!(properties.references[0].bytes, 0..2);
    }
    Ok(())
}

#[test]
fn text_typed_behind_a_link_takes_a_format_in_the_same_save() -> Result<()> {
    let whole = format!("{}{}", styled("A", "b"), link(&styled("B", "i")));
    let (package, doc) = open(Transitional, &format!("<w:p>{whole}{}</w:p>", run("C")))?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let edited = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(2..2, "1")])?;
        let bold = eoc_model::Format {
            bold: Some(true),
            ..Default::default()
        };
        tx.set_text_format(id, 2..4, bold)
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    assert!(markup(&copy, MAIN)?.contains(&whole));
    let again = reopened.snapshot()?;
    let new = again.model().order()[0];
    assert_eq!(
        again.model().text_formats(new)?,
        edited.model().text_formats(id)?
    );
    Ok(())
}

#[test]
fn paragraphs_come_and_go_inside_a_field_or_bookmark_that_reaches_over_them() -> Result<()> {
    let paragraph = |inner: String| format!("<w:p>{inner}</w:p>");
    let field = [
        paragraph(format!(
            "{}{BEGIN}{}{SEPARATE}{}",
            run("A"),
            code(" INDEX "),
            run("B")
        )),
        paragraph(run("C")),
        paragraph(run("D")),
        paragraph(format!("{}{END}", run("E"))),
    ];
    let marked = [
        paragraph(format!("{OPEN}{}", run("A"))),
        paragraph(run("C")),
        paragraph(run("D")),
        paragraph(format!("{}{CLOSE}", run("E"))),
    ];
    for (blocks, halves) in [(field, None), (marked, Some([OPEN, CLOSE]))] {
        let (package, doc) = open(Transitional, &blocks.concat())?;
        let mut base = doc.snapshot()?;
        let source = markup(&package, MAIN)?.to_owned();
        let ids = base.model().order().to_vec();
        for index in [1, 2] {
            let gone = doc.edit(base.version(), |tx| tx.remove(ids[index]).map(drop))?;
            let (copy, _) = Package::open(&package.encode(&gone)?)?;
            assert_eq!(markup(&copy, MAIN)?, source.replace(&blocks[index], ""));
            base = doc.undo(gone.version())?;
        }
        for (index, id) in ids.iter().enumerate() {
            let added = doc.edit(base.version(), |tx| {
                let end = EditTarget::Object(*id).text(tx.model())?.len();
                tx.split_paragraph(*id, end).map(drop)
            })?;
            let (copy, reopened) = Package::open(&package.encode(&added)?)?;
            let saved = markup(&copy, MAIN)?;
            let at = saved.find(&blocks[index]).unwrap() + blocks[index].len();
            assert!(saved[at..].starts_with("<w:p"), "{saved}");
            let again = reopened.snapshot()?;
            let new = again.model().order()[index + 1];
            assert_eq!(model_text(again.model(), new)?, "");
            base = doc.undo(added.version())?;
        }
        // One end of a field does not go alone. That of a bookmark moves to the text beside it.
        for (index, half) in [0, 3].into_iter().enumerate() {
            let gone = doc.edit(base.version(), |tx| tx.remove(ids[half]).map(drop));
            let Some(marks) = halves else {
                assert_eq!(gone.err(), Some(restricted(ids[half])));
                continue;
            };
            let gone = gone?;
            let (copy, _) = Package::open(&package.encode(&gone)?)?;
            assert_eq!(
                markup(&copy, MAIN)?,
                source.replace(&blocks[half], marks[index])
            );
            base = doc.undo(gone.version())?;
        }
    }
    // A bookmark with nothing left in it goes as a whole.
    let body = format!(
        "<w:p>{OPEN}{}</w:p>{CLOSE}<w:p>{}</w:p>",
        run("A"),
        run("B")
    );
    let (package, doc) = open(Transitional, &body)?;
    let base = doc.snapshot()?;
    let first = base.model().order()[0];
    let gone = doc.edit(base.version(), |tx| tx.remove(first).map(drop))?;
    let (copy, _) = Package::open(&package.encode(&gone)?)?;
    assert!(!markup(&copy, MAIN)?.contains("bookmark"));
    Ok(())
}

#[test]
fn a_contents_list_grows_at_its_end_and_keeps_its_first_entry_and_its_closing_paragraph()
-> Result<()> {
    let first = format!(
        "<w:p>{BEGIN}{}{SEPARATE}{}</w:p>",
        code(r#" TOC \o "1-3" "#),
        run("A")
    );
    let last = format!("<w:p>{}</w:p>", run("B"));
    let close = format!("<w:p>{END}</w:p>");
    let body = format!("{first}{last}{close}<w:p>{}</w:p>", run("C"));
    let (package, doc) = open(Transitional, &body)?;
    let mut base = doc.snapshot()?;
    let source = markup(&package, MAIN)?.to_owned();
    let ids = base.model().order().to_vec();
    assert_refs(base.model(), 2, "", &[kept(0..0, KeptMarkup::FieldEnd)])?;
    for id in [ids[0], ids[2]] {
        let gone = doc.edit(base.version(), |tx| tx.remove(id).map(drop));
        assert_eq!(gone.err(), Some(restricted(id)));
    }
    // Text behind the end of the list stands outside of it.
    types(
        &body,
        2,
        0,
        &close,
        &close.replace("</w:p>", &format!("{TYPED}</w:p>")),
    )?;
    let gone = doc.edit(base.version(), |tx| tx.remove(ids[1]).map(drop))?;
    let (copy, _) = Package::open(&package.encode(&gone)?)?;
    assert_eq!(markup(&copy, MAIN)?, source.replace(&last, ""));
    base = doc.undo(gone.version())?;
    for (id, place, listed) in [
        (ids[0], &first, true),
        (ids[1], &last, true),
        (ids[2], &close, false),
    ] {
        let end = usize::from(id != ids[2]);
        let added = doc.edit(base.version(), |tx| tx.split_paragraph(id, end).map(drop))?;
        let (copy, reopened) = Package::open(&package.encode(&added)?)?;
        let saved = markup(&copy, MAIN)?;
        let at = saved.find(place.as_str()).unwrap() + place.len();
        assert!(saved[at..].starts_with("<w:p"), "{saved}");
        let again = reopened.snapshot()?;
        let index = ids.iter().position(|other| *other == id).unwrap() + 1;
        let new = again.model().order()[index];
        let properties = again.model().paragraph_properties(new)?;
        assert_eq!(properties.continues_contents, listed);
        base = doc.undo(added.version())?;
    }
    // The whole list goes at once.
    let empty = doc.edit(base.version(), |tx| {
        ids[..3].iter().try_for_each(|id| tx.remove(*id).map(drop))
    })?;
    let (copy, _) = Package::open(&package.encode(&empty)?)?;
    assert!(!markup(&copy, MAIN)?.contains("fldChar"));
    Ok(())
}
