use std::io::{Cursor, Read, Write};

use eoc::model::{
    Alignment, Capability, Crop, DiagnosticKind, Drawing, Equation, EquationAlignment, Location,
    ModelError, Object, ParagraphFormat, Picture, Shape, Snapshot,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    EditTarget, FileError, FileFormat, Input, Progress, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const MAIN: &str = "word/document.xml";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const FRACTION: &str = "<q:oMath><q:f><q:num><q:r><q:t>&#49;</q:t></q:r></q:num><q:den><q:r><q:t>2</q:t></q:r></q:den></q:f></q:oMath>";
const DISPLAY: &str = r#"<q:oMathPara><q:oMathParaPr><q:jc q:val="right"/></q:oMathParaPr><q:oMath><q:r><q:t>7</q:t></q:r></q:oMath></q:oMathPara>"#;

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/officeDocument/math",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/officeDocument/2006/math",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn atom(value: &str) -> Equation {
    Equation::Atom(value.into())
}

fn fraction(denominator: Equation) -> Equation {
    Equation::Fraction {
        numerator: atom("1").into(),
        denominator: denominator.into(),
    }
}

fn main_xml(bytes: &[u8]) -> Result<String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut main = String::new();
    zip.by_name(MAIN)?.read_to_string(&mut main)?;
    Ok(main)
}

fn fixture(class: Conformance, body: &str, protected: bool) -> Result<Vec<u8>> {
    let (math, rel) = namespaces(class);
    let mut blank = Session::default();
    let id = blank.create(FileFormat::Docx(class))?;
    let text = |part| std::str::from_utf8(blank.part(id, part)?).map_err(|_| FileError::InvalidXml);
    let main = text(MAIN)?;
    let doc = roxmltree::Document::parse(main).map_err(|_| FileError::InvalidXml)?;
    let word = doc
        .root_element()
        .tag_name()
        .namespace()
        .ok_or(FileError::InvalidXml)?;
    let document = main
        .replace("<w:body>", &format!(r#"<w:body xmlns:q="{math}">"#))
        .replace("<w:p/>", body);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, data: &[u8]| -> Result<()> {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(data)?;
        Ok(())
    };
    for part in blank.parts(id)? {
        match part.name {
            MAIN => add(MAIN, document.as_bytes())?,
            "word/_rels/document.xml.rels" | "word/settings.xml" if protected => {}
            name => add(name, blank.part(id, name)?)?,
        }
    }
    if protected {
        let settings = format!(
            r#"<w:settings xmlns:w="{word}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        );
        let links = format!(
            r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{rel}/settings" Target="settings.xml"/><Relationship Id="rId2" Type="{rel}/styles" Target="styles.xml"/></Relationships>"#
        );
        add("word/settings.xml", settings.as_bytes())?;
        add("word/_rels/document.xml.rels", links.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn reopen(bytes: &[u8], class: Conformance, expected: &Snapshot) -> Result<Snapshot> {
    let mut copy = Session::default();
    let id = copy.open_bytes(bytes)?;
    assert_eq!(copy.input(id)?, Input::Document(FileFormat::Docx(class)));
    let snapshot = copy.document(id)?.snapshot()?;
    let old = expected.model();
    let new = snapshot.model();
    assert_eq!(new.order().len(), old.order().len());
    for (&a, &b) in old.order().iter().zip(new.order()) {
        assert_eq!(old.object(a)?, new.object(b)?);
        if matches!(old.object(a)?, Object::Paragraph(_)) {
            assert_eq!(old.paragraph_format(a)?, new.paragraph_format(b)?);
        }
    }
    Ok(snapshot)
}

#[test]
fn new_display_math_supports_subtree_edits_history_and_removal() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(FileFormat::Docx(class))?;
        let blank = session.document(id)?.snapshot()?;
        let first = blank.model().order()[0];
        let inserted = session.document(id)?.edit(blank.version(), |tx| {
            tx.set_paragraph_format(
                first,
                ParagraphFormat {
                    alignment: Some(Alignment::Center),
                    ..Default::default()
                },
            )?;
            tx.insert(Object::Equation(fraction(atom("2")))).map(drop)
        })?;
        let bytes = session.encode(&inserted, SaveTarget::NewFile)?;
        let xml = main_xml(&bytes)?;
        let raw = roxmltree::Document::parse(&xml).map_err(|_| FileError::InvalidXml)?;
        let ns = namespaces(class).0;
        let display = raw
            .descendants()
            .find(|n| n.has_tag_name((ns, "oMathPara")))
            .unwrap();
        assert_eq!(display.parent_element().unwrap().tag_name().name(), "p");
        assert!(
            display
                .first_element_child()
                .unwrap()
                .has_tag_name((ns, "oMath"))
        );
        reopen(&bytes, class, &inserted)?;
        let opened = session.open_bytes(&bytes)?;
        let doc = session.document(opened)?;
        let base = doc.snapshot()?;
        let key = base.model().order()[1];
        let square = Equation::Power {
            base: atom("3").into(),
            exponent: atom("2").into(),
        };
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_equation_part(key, &[1], square.clone())
        })?;
        assert_eq!(
            edited.model().object(key)?,
            &Object::Equation(fraction(square))
        );
        let undo = doc.undo(edited.version())?;
        assert_eq!(main_xml(&session.encode(&undo, SaveTarget::NewFile)?)?, xml);
        assert!(!doc.is_modified()?);
        let redo = doc.redo(undo.version())?;
        reopen(&session.encode(&redo, SaveTarget::NewFile)?, class, &edited)?;
        let deleted = doc.edit(redo.version(), |tx| tx.remove(key).map(drop))?;
        let saved = session.encode(&deleted, SaveTarget::NewFile)?;
        assert!(!main_xml(&saved)?.contains("oMath"));
        reopen(&saved, class, &deleted)?;
        let restored = doc.undo(deleted.version())?;
        reopen(
            &session.encode(&restored, SaveTarget::NewFile)?,
            class,
            &edited,
        )?;
    }
    Ok(())
}

#[test]
fn mixed_paragraphs_load_by_paragraph_and_keep_other_runs_verbatim() -> Result<()> {
    for class in [Strict, Transitional] {
        let left = r#"<w:r><w:rPr><w:b/></w:rPr><w:t>形式</w:t></w:r>"#;
        let right = r#"<w:r><w:t xml:space="preserve"> EOC </w:t></w:r>"#;
        let tail = "<w:p><w:r><w:t>形势</w:t></w:r></w:p>";
        let body = format!("<w:p>{left}{FRACTION}{right}</w:p><w:p>{DISPLAY}</w:p>{tail}");
        let bytes = fixture(class, &body, false)?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.load_progress(id)?.body,
            Progress {
                loaded: 1,
                total: 3
            }
        );
        let first = session.document(id)?.snapshot()?;
        let &[paragraph, inline] = first.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(
            first.model().object(paragraph)?,
            &Object::Paragraph("形式 EOC ".into())
        );
        assert_eq!(
            first.model().object(inline)?,
            &Object::Equation(fraction(atom("2")))
        );
        let edited = session.document(id)?.edit(first.version(), |tx| {
            tx.replace_equation_part(inline, &[1], atom("3"))
        })?;
        assert_eq!(
            session.encode(&edited, SaveTarget::NewFile),
            Err(FileError::Incomplete)
        );
        for loaded in [2, 3] {
            let batch = session.prepare_load(id, 1)?.ok_or(FileError::Incomplete)?;
            session.publish_load(id, batch)?;
            assert_eq!(
                session.load_progress(id)?.body,
                Progress { loaded, total: 3 }
            );
        }
        let doc = session.document(id)?;
        let full = doc.snapshot()?;
        let &[owner, kept, display, _] = full.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!((owner, kept), (paragraph, inline));
        assert_eq!(
            full.model().object(kept)?,
            &Object::Equation(fraction(atom("3")))
        );
        assert_eq!(full.model().object(display)?, &Object::Equation(atom("7")));
        let saved = session.encode(&full, SaveTarget::NewFile)?;
        let xml = main_xml(&saved)?;
        for piece in [
            left,
            right,
            DISPLAY,
            tail,
            "<q:num><q:r><q:t>&#49;</q:t></q:r></q:num>",
        ] {
            assert!(xml.contains(piece));
        }
        reopen(&saved, class, &full)?;
        let original = doc.undo(full.version())?;
        assert_eq!(
            main_xml(&session.encode(&original, SaveTarget::NewFile)?)?,
            main_xml(&bytes)?
        );
        let again = doc.redo(original.version())?;
        let changed = doc.edit(again.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(paragraph), &[(0.."形式".len(), "形势")])?;
            tx.replace_equation_part(display, &[], atom("8"))
        })?;
        let updated = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = main_xml(&updated)?;
        assert!(xml.contains(r#"<q:oMathParaPr><q:jc q:val="right"/></q:oMathParaPr>"#));
        assert!(xml.contains(right));
        reopen(&updated, class, &changed)?;
        let removed = doc.edit(changed.version(), |tx| tx.remove(inline).map(drop))?;
        let output = session.encode(&removed, SaveTarget::NewFile)?;
        assert!(!main_xml(&output)?.contains("<q:f>"));
        reopen(&output, class, &removed)?;
        let split = doc.edit(doc.undo(removed.version())?.version(), |tx| {
            tx.move_to(inline, 3)
        })?;
        assert_eq!(
            session.encode(&split, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn only_the_permitted_formula_outside_locked_content_can_change() -> Result<()> {
    for class in [Strict, Transitional] {
        let body = format!(
            r#"<w:p>{FRACTION}</w:p>
            <w:p><w:permStart w:id="1" w:edGrp="everyone"/>{FRACTION}<w:permEnd w:id="1"/></w:p>
            <w:permStart w:id="2" w:edGrp="everyone"/>
            <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr>
            <w:sdtContent><w:p>{FRACTION}</w:p></w:sdtContent></w:sdt><w:permEnd w:id="2"/>"#
        );
        let bytes = fixture(class, &body, true)?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        let first = session.document(id)?.snapshot()?;
        let locked = first.model().order()[0];
        let denied = |object| ModelError::Restricted {
            object: Some(object),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        };
        assert_eq!(
            session
                .document(id)?
                .edit(first.version(), |tx| tx.replace_equation_part(
                    locked,
                    &[0],
                    atom("3")
                ))
                .err(),
            Some(denied(locked))
        );
        let batch = session.prepare_load(id, 2)?.ok_or(FileError::Incomplete)?;
        session.publish_load(id, batch)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let &[first, owner, allowed, control] = base.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(first, locked);
        assert_eq!(base.model().capability(owner)?, Capability::ReadOnly);
        assert_eq!(base.model().capability(allowed)?, Capability::Editable);
        for key in [locked, control] {
            let result = doc.edit(base.version(), |tx| {
                tx.replace_equation_part(allowed, &[1], atom("5"))?;
                tx.replace_equation_part(key, &[1], atom("6"))
            });
            assert_eq!(result.err(), Some(denied(key)));
            assert_eq!(doc.snapshot()?.version(), base.version());
        }
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_equation_part(allowed, &[1], atom("3"))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(main_xml(&saved)?.matches(FRACTION).count(), 2);
        let round = reopen(&saved, class, &changed)?;
        assert_eq!(
            round.model().capability(round.model().order()[3])?,
            Capability::ReadOnly
        );
        let removing = doc.edit(changed.version(), |tx| tx.remove(allowed).map(drop));
        // The equation belongs to the text of its paragraph, which is protected.
        assert_eq!(removing.err(), Some(denied(owner)));
    }
    Ok(())
}

#[test]
fn unsupported_math_fields_and_revisions_are_located_and_preserved() -> Result<()> {
    for class in [Strict, Transitional] {
        let unknown = r#"<q:oMath><q:limLow><q:e><q:r><q:t>1</q:t></q:r></q:e><q:lim><q:r><q:t>2</q:t></q:r></q:lim></q:limLow></q:oMath>"#;
        let protected = format!(
            r#"<w:p><w:r><w:t>EOC</w:t></w:r>{unknown}</w:p>
            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r>{FRACTION}<w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
            <w:p><w:ins w:id="1" w:author="EOC">{FRACTION}</w:ins></w:p>"#
        );
        let bytes = fixture(class, &format!("{protected}<w:p>{FRACTION}</w:p>"), false)?;
        let source = main_xml(&bytes)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let &[opaque, field, revision, valid] = base.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert!(base.model().diagnostics().any(|issue| {
            issue.kind == DiagnosticKind::UnsupportedObject
                && matches!(&issue.location,
                Location::Source { part, bytes, object: Some(key) }
                    if part.as_ref() == MAIN && *key == opaque && &source[bytes.clone()] == unknown)
        }));
        for key in [opaque, field, revision] {
            assert_eq!(base.model().capability(key)?, Capability::Preserve);
            assert!(matches!(
                doc.edit(base.version(), |tx| tx.remove(key).map(drop)),
                Err(ModelError::Restricted {
                    reason: DiagnosticKind::UnsupportedObject,
                    ..
                })
            ));
        }
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_equation_part(valid, &[0], atom("4"))
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(main_xml(&output)?.contains(&protected));
        reopen(&output, class, &changed)?;
    }
    Ok(())
}

#[test]
fn interleaved_equations_and_a_picture_keep_their_anchor_order_and_media() -> Result<()> {
    let gif: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(FileFormat::Docx(class))?;
        let doc = session.document(id)?;
        let picture = Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 250_000,
            height_emu: 700_000,
            shape: Shape::Picture(Picture {
                data: eoc::render::picture_data(gif.into())?,
                crop: Crop::default(),
                alt_text: "EOC".into(),
            }),
        });
        let inserted = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(picture.clone()).map(drop)
        })?;
        let image = session.encode(&inserted, SaveTarget::NewFile)?;
        let xml = main_xml(&image)?;
        let ns = namespaces(class).0;
        let mixed = xml
            .replace("<w:body>", &format!(r#"<w:body xmlns:q="{ns}">"#))
            .replace("<w:r><w:drawing", &format!("{FRACTION}<w:r><w:drawing"))
            .replace(
                "</w:drawing></w:r>",
                &format!("</w:drawing></w:r>{FRACTION}"),
            );
        let mut zip = ZipArchive::new(Cursor::new(&image))?;
        let mut output = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..zip.len() {
            let file = zip.by_index(index)?;
            if file.name()? == MAIN {
                output.start_file(MAIN, SimpleFileOptions::default())?;
                output.write_all(mixed.as_bytes())?;
            } else {
                output.raw_copy_file(file)?;
            }
        }
        let source = output.finish()?.into_inner();
        let opened = session.open_bytes(&source)?;
        let doc = session.document(opened)?;
        let base = doc.snapshot()?;
        let &[_, owner, a, image, b] = base.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(
            base.model().object(owner)?,
            &Object::Paragraph(String::new())
        );
        assert_eq!(base.model().object(image)?, &picture);
        let mut resized = picture.clone();
        let Object::Drawing(drawing) = &mut resized else {
            return Err(FileError::InvalidPackage);
        };
        drawing.width_emu = 500_000;
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_equation_part(a, &[0], atom("4"))?;
            tx.replace(image, resized)?;
            tx.remove(b).map(drop)
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        reopen(&saved, class, &changed)?;
        let only_image = doc.edit(changed.version(), |tx| tx.remove(a).map(drop))?;
        let saved = session.encode(&only_image, SaveTarget::NewFile)?;
        assert!(!main_xml(&saved)?.contains("oMath"));
        reopen(&saved, class, &only_image)?;
    }
    Ok(())
}

/// The markup that Word 16 writes for a fraction, with its font settings in every part.
#[test]
fn the_font_settings_of_word_are_reported_and_stay_when_the_equation_changes() -> Result<()> {
    let font = r#"<w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/></w:rPr>"#;
    let control = r#"<q:ctrlPr><w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/><w:i/></w:rPr></q:ctrlPr>"#;
    let run = |text: &str| format!("<q:r>{font}<q:t>{text}</q:t></q:r>");
    let body = format!(
        r#"<w:p w:rsidR="002640FD"><q:oMathPara><q:oMath>{}{}<q:f><q:fPr>{control}</q:fPr><q:num>{}</q:num><q:den>{}</q:den></q:f></q:oMath></q:oMathPara></w:p>"#,
        run("x"),
        run("="),
        run("1"),
        run("2")
    );
    let bytes = fixture(Transitional, &body, false)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let before = document.snapshot()?;
    let model = before.model();
    let equations = model
        .walk()
        .filter(|&id| matches!(model.object(id), Ok(Object::Equation(_))));
    let [equation] = equations.collect::<Vec<_>>()[..] else {
        panic!("the equation was not read");
    };
    let expected =
        |denominator| Equation::Row(vec![atom("x"), atom("="), fraction(atom(denominator))]);
    assert_eq!(model.object(equation)?, &Object::Equation(expected("2")));
    assert!(model.unread().is_empty());
    let options = model
        .diagnostics()
        .filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption);
    assert_eq!(options.count(), 1);

    let after = document.edit(before.version(), |tx| {
        tx.replace(equation, Object::Equation(expected("3")))
    })?;
    let saved = session.encode(&after, SaveTarget::NewFile)?;
    let (old, new) = (main_xml(&bytes)?, main_xml(&saved)?);
    assert_eq!(new, old.replace("<q:t>2</q:t>", "<q:t>3</q:t>"));
    reopen(&saved, Transitional, &after)?;
    Ok(())
}

#[test]
fn runs_and_signs_of_an_equation_keep_the_font_sizes_that_they_state() -> Result<()> {
    let look = |size: &str| format!(r#"<w:rPr><w:sz w:val="{size}"/><w:szCs w:val="90"/></w:rPr>"#);
    let body = format!(
        r#"<w:p><q:oMath><q:r>{}<q:t>x</q:t></q:r><q:f><q:fPr><q:ctrlPr>{}</q:ctrlPr></q:fPr><q:num><q:r><q:t>1</q:t></q:r></q:num><q:den><q:r>{}<q:t>2</q:t></q:r></q:den></q:f></q:oMath></w:p>"#,
        look("40"),
        look("25"),
        look("none")
    );
    let bytes = fixture(Transitional, &body, false)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let before = document.snapshot()?;
    let model = before.model();
    let equation = model
        .walk()
        .find(|&id| matches!(model.object(id), Ok(Object::Equation(_))))
        .expect("the equation was not read");
    let size = std::num::NonZeroU32::new;
    let expected = [None, size(2000), size(1250), None, None];
    assert_eq!(model.equation_sizes(equation)?, expected);
    // Another text keeps them, another structure only where all agree.
    let after = document.edit(before.version(), |tx| {
        tx.replace_equation_part(equation, &[0], atom("y"))
    })?;
    assert_eq!(after.model().equation_sizes(equation)?, expected);
    let after = document.edit(after.version(), |tx| {
        tx.replace(equation, Object::Equation(atom("y")))
    })?;
    assert!(after.model().equation_sizes(equation)?.is_empty());
    Ok(())
}

/// Word keeps equations with a line break between them, or without anything, in one display paragraph.
#[test]
fn a_display_paragraph_with_several_equations_gives_all_and_goes_with_the_last() -> Result<()> {
    for settings in ["", r#"<q:oMathParaPr><q:jc q:val="left"/></q:oMathParaPr>"#] {
        let second = FRACTION.replace("<q:t>2<", "<q:t>3<");
        let body = format!(
            r#"<w:p w:rsidR="002640FD"><q:oMathPara>{settings}{FRACTION}{second}</q:oMathPara></w:p>"#
        );
        let bytes = fixture(Transitional, &body, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let document = session.document(id)?;
        let before = document.snapshot()?;
        let model = before.model();
        assert!(model.unread().is_empty());
        let named = |d: &&eoc::model::Diagnostic| d.kind == DiagnosticKind::UnsupportedObject;
        assert_eq!(model.diagnostics().filter(named).count(), 0);
        let &[owner, first, last] = model.order() else {
            panic!("{:?}", model.order());
        };
        let side = if settings.is_empty() {
            EquationAlignment::Group
        } else {
            EquationAlignment::Left
        };
        for (id, below) in [(first, "2"), (last, "3")] {
            assert_eq!(model.equation_alignment(id)?, side);
            assert_eq!(model.picture_anchor(id)?, Some((owner, 0)));
            assert_eq!(model.object(id)?, &Object::Equation(fraction(atom(below))));
        }
        let same = session.encode(&before, SaveTarget::NewFile)?;
        assert_eq!(main_xml(&same)?, main_xml(&bytes)?);

        let changed = document.edit(before.version(), |tx| {
            tx.replace_equation_part(last, &[1], atom("4"))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        reopen(&saved, Transitional, &changed)?;
        let one = document.edit(changed.version(), |tx| tx.remove(first).map(drop))?;
        let saved = session.encode(&one, SaveTarget::NewFile)?;
        let xml = main_xml(&saved)?;
        assert_eq!(xml.matches("<q:oMathPara>").count(), 1);
        assert_eq!(xml.matches("<q:oMath>").count(), 1);
        reopen(&saved, Transitional, &one)?;
        let none = document.edit(one.version(), |tx| tx.remove(last).map(drop))?;
        let saved = session.encode(&none, SaveTarget::NewFile)?;
        assert!(!main_xml(&saved)?.contains("oMath"));
        reopen(&saved, Transitional, &none)?;
    }
    Ok(())
}

/// Word gives its paragraphs attributes, so an equation never was a block of its own there.
#[test]
fn an_equation_keeps_its_place_in_the_text_when_the_text_and_the_document_change() -> Result<()> {
    let body = format!(
        r#"<w:p w:rsidR="002640FD"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">ab </w:t></w:r>{FRACTION}<w:r><w:t xml:space="preserve"> cd</w:t></w:r></w:p>"#
    );
    let bytes = fixture(Transitional, &body, false)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let first = document.snapshot()?;
    let &[paragraph, equation] = first.model().order() else {
        panic!("{:?}", first.model().order());
    };
    assert_eq!(
        first.model().object(paragraph)?,
        &Object::Paragraph("ab  cd".into())
    );
    assert_eq!(
        first.model().picture_anchor(equation)?,
        Some((paragraph, 3))
    );
    assert_eq!(
        main_xml(&session.encode(&first, SaveTarget::NewFile)?)?,
        main_xml(&bytes)?
    );

    let typed = document.edit(first.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(paragraph), &[(0..1, "xyz")])
    })?;
    assert_eq!(
        typed.model().picture_anchor(equation)?,
        Some((paragraph, 5))
    );
    let saved = session.encode(&typed, SaveTarget::NewFile)?;
    let again = reopen(&saved, Transitional, &typed)?;
    let &[owner, moved] = again.model().order() else {
        panic!("{:?}", again.model().order());
    };
    assert_eq!(again.model().picture_anchor(moved)?, Some((owner, 5)));

    let changed = document.edit(typed.version(), |tx| {
        tx.replace_equation_part(equation, &[1], atom("9"))
    })?;
    assert_eq!(
        changed.model().picture_anchor(equation)?,
        Some((paragraph, 5))
    );
    let typed = document.undo(changed.version())?;

    // A new one in the middle of a run divides the run and keeps its look on both sides.
    let inserted = document.edit(typed.version(), |tx| {
        let new = tx.insert(Object::Equation(atom("7")))?;
        tx.move_block(new, eoc::model::Place::Body(1))?;
        tx.set_picture_anchor(new, paragraph, 2)
    })?;
    let saved = session.encode(&inserted, SaveTarget::NewFile)?;
    let again = reopen(&saved, Transitional, &inserted)?;
    let places: Vec<_> = again.model().order()[1..]
        .iter()
        .map(|&id| {
            again
                .model()
                .picture_anchor(id)
                .map(|a| a.map(|(_, at)| at))
        })
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(places, [Some(2), Some(5)]);
    assert_eq!(main_xml(&saved)?.matches("<w:b/>").count(), 2);
    Ok(())
}
