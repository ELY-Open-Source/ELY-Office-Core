use eoc_model::{Model, Object};

use super::{CONTENT, blank, cm, text};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, OdfVersion, Parts, Result, odf, textbox, xml};

pub(crate) fn build(model: &Model, version: OdfVersion) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, version)?;
    let (head, tail) = parts
        .text(CONTENT)?
        .split_once(blank())
        .ok_or(Error::InvalidPackage)?;
    let mut remaining = parts
        .entries()
        .filter(|part| part.name != CONTENT)
        .try_fold(MAX_EXPANDED_BYTES, |left, part| {
            left.checked_sub(part.size).ok_or(Error::Limit)
        })?;
    let mut content = String::new();
    let mut append = |fragment: &str| -> Result<()> {
        remaining = remaining.checked_sub(fragment.len()).ok_or(Error::Limit)?;
        content
            .try_reserve(fragment.len())
            .map_err(|_| Error::Limit)?;
        content.push_str(fragment);
        Ok(())
    };
    append(head)?;
    let mut decoded = MAX_EXPANDED_BYTES;
    let mut objects = model.order().iter().copied().enumerate().peekable();
    for (page, &slide) in model.slides().iter().enumerate() {
        append(&format!(
            r#"<draw:page draw:name="Slide {}" draw:master-page-name="Default">"#,
            page + 1
        ))?;
        while let Some(&(index, id)) = objects.peek()
            && model.slide_of(id)? == Some(slide)
        {
            let ((x, y, width, height), value) = textbox(model, id)?;
            decoded = decoded
                .checked_sub(size_of::<Object>())
                .and_then(|left| left.checked_sub(value.len()))
                .ok_or(Error::Limit)?;
            append(&format!(
                r#"<draw:frame draw:name="TextBox {}" svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}"><draw:text-box><text:p>"#,
                index + 1,
                cm(x.into()),
                cm(y.into()),
                cm(width.into()),
                cm(height.into())
            ))?;
            append(&text::content(value, false)?)?;
            append("</text:p></draw:text-box></draw:frame>")?;
            objects.next();
        }
        append("</draw:page>")?;
    }
    if objects.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    append(tail)?;
    xml::parse(&content)?;
    parts.set(CONTENT, content)?;
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Conformance, FileFormat, Input, Package};
    use eoc_model::{Capability, Drawing, Shape};

    fn drawing(x: i64, shape: Shape) -> Object {
        Object::Drawing(Drawing {
            left_emu: x,
            top_emu: -12701,
            width_emu: 914401,
            height_emu: 381001,
            shape,
        })
    }

    #[test]
    fn loaded_pptx_and_odp_text_boxes_keep_their_content_and_bounds() -> Result<()> {
        let (package, document) = Package::create(FileFormat::Pptx(Conformance::Strict))?;
        let frame = drawing(-1, Shape::TextBox("  初版往返校验文本\t<&>\n ".into()));
        let edited = document.edit(document.snapshot()?.version(), |tx| {
            tx.insert(frame.clone())?;
            Ok(())
        })?;
        let mut source = Package::open(&package.encode(&edited)?)?.1.snapshot()?;
        for version in [OdfVersion::V1_2, OdfVersion::V1_4Extended] {
            let bytes = build(source.model(), version)?.encode()?;
            source = Package::open(&bytes)?.1.snapshot()?;
            let model = source.model();
            assert_eq!(model.slides().len(), 1);
            assert_eq!(model.order().len(), 1);
            assert_eq!(model.object(model.order()[0])?, &frame);
        }
        Ok(())
    }

    #[test]
    fn reordered_pages_and_editable_frames_reopen_in_every_profile() -> Result<()> {
        let mut model = Model::default();
        let last = model.begin_slide()?;
        let c = model.insert(drawing(3, Shape::TextBox("初版往返校验文本".into())))?;
        model.begin_slide()?;
        let a = model.insert(drawing(-1, Shape::TextBox("  EOC\t<&>\n\n  ".into())))?;
        let b = model.insert(drawing(2, Shape::TextBox(String::new())))?;
        model.begin_slide()?;
        model.move_slide(last, 2)?;
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let bytes = build(&model, version)?.encode()?;
            let (package, document) = Package::open(&bytes)?;
            assert_eq!(package.input(), Input::Document(FileFormat::Odp(version)));
            let before = document.snapshot()?;
            let loaded = before.model();
            assert_eq!(loaded.slides().len(), 3);
            assert_eq!(loaded.order().len(), 3);
            for (&id, (page, original)) in loaded.order().iter().zip([(0, a), (0, b), (2, c)]) {
                assert_eq!(loaded.slide_of(id)?, Some(loaded.slides()[page]));
                assert_eq!(loaded.object(id)?, model.object(original)?);
                assert_eq!(loaded.capability(id)?, Capability::Editable);
            }
            let id = loaded.order()[2];
            let edited = document.edit(before.version(), |tx| {
                tx.replace(id, drawing(3, Shape::TextBox("修订后往返校验文本".into())))
            })?;
            let reopened = Package::open(&package.encode(&edited)?)?.1.snapshot()?;
            let saved = reopened.model();
            assert_eq!(saved.slides().len(), 3);
            assert_eq!(saved.order().len(), 3);
            assert_eq!(saved.slide_of(saved.order()[2])?, Some(saved.slides()[2]));
            assert_eq!(saved.object(saved.order()[2])?, edited.model().object(id)?);
        }
        Ok(())
    }

    #[test]
    fn empty_deck_does_not_inherit_the_template_page() -> Result<()> {
        let bytes = build(&Model::default(), OdfVersion::V1_4)?.encode()?;
        let snapshot = Package::open(&bytes)?.1.snapshot()?;
        assert!(snapshot.model().slides().is_empty());
        assert!(snapshot.model().order().is_empty());
        Ok(())
    }

    #[test]
    fn reject_unplaced_or_unrepresentable_objects() -> Result<()> {
        let mut model = Model::default();
        model.begin_slide()?;
        model.insert(drawing(1, Shape::TextBox("EOC".into())))?;
        model.begin_slide()?;
        let id = model.insert(drawing(2, Shape::TextBox(String::new())))?;
        model.move_to(id, 0)?;
        assert!(matches!(
            build(&model, OdfVersion::V1_3),
            Err(Error::Unrepresentable)
        ));
        model.move_to(id, 1)?;
        for shape in [Shape::Rectangle, Shape::TextBox("\r".into())] {
            model.replace(id, drawing(2, shape))?;
            assert!(matches!(
                build(&model, OdfVersion::V1_3),
                Err(Error::Unrepresentable)
            ));
        }
        Ok(())
    }
}
