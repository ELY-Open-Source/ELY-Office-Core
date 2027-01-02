use eoc_model::{Model, PlaceholderKind, SlidePaper};
use roxmltree::Node;

use super::{CONTENT, DRAW, OFFICE, PRESENTATION, STYLE, SVG, blank, cm};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, OdfVersion, Parts, Result, odf};

fn notes_frames(paper: &SlidePaper, inherited: Option<&SlidePaper>, number: usize) -> String {
    use PlaceholderKind::{Body, SlideImage};
    let mut result = String::new();
    for kind in [SlideImage, Body] {
        let Some(rect) = paper.fields.get(&kind).and_then(|field| field.frame) else {
            continue;
        };
        if inherited
            .and_then(|master| master.fields.get(&kind))
            .and_then(|f| f.frame)
            == Some(rect)
        {
            continue;
        }
        let bounds = format!(
            r#"xmlns:draw="{DRAW}" xmlns:svg="{SVG}" svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}""#,
            cm(rect.left_emu.into()),
            cm(rect.top_emu.into()),
            cm(rect.width_emu.into()),
            cm(rect.height_emu.into())
        );
        if kind == SlideImage {
            result.push_str(&format!(
                r#"<draw:page-thumbnail {bounds} draw:page-number="{number}"/>"#
            ));
        } else {
            result.push_str(&format!(r#"<draw:frame {bounds} xmlns:p="{PRESENTATION}" p:class="notes"><draw:text-box/></draw:frame>"#));
        }
    }
    result
}

fn notes<'a, 'i>(owner: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    owner
        .children()
        .find(|n| n.has_tag_name((PRESENTATION, "notes")))
}

/// `layout` names the page of notes, without which PowerPoint calls a master page damaged.
fn add_frames(
    owner: Node<'_, '_>,
    frames: &str,
    layout: Option<&str>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(notes) = notes(owner) {
        edits.append(notes, frames.to_owned())
    } else {
        edits.append(
            owner,
            format!(
                r#"<p:notes xmlns:p="{PRESENTATION}"{}>{frames}</p:notes>"#,
                layout.map_or_else(String::new, |name| {
                    format!(r#" xmlns:s="{STYLE}" s:page-layout-name="{name}""#)
                })
            ),
        )
    }
}

fn write_notes_frames(parts: &mut Parts, model: &Model) -> Result<()> {
    let master = model.notes_master();
    let shared = notes_frames(master, None, 1);
    if !shared.is_empty() {
        let source = parts.text(odf::STYLES)?;
        let styles = parse(source)?;
        let masters = styles
            .root_element()
            .children()
            .find(|n| n.has_tag_name((OFFICE, "master-styles")))
            .ok_or(Error::InvalidPackage)?;
        let mut edits = Edits::default();
        let pages = || {
            masters
                .children()
                .filter(|n| n.has_tag_name((STYLE, "master-page")))
        };
        let layout = pages()
            .filter_map(notes)
            .find_map(|n| n.attribute((STYLE, "page-layout-name")))
            .map(escape)
            .transpose()?;
        for node in pages() {
            add_frames(node, &shared, layout.as_deref(), &mut edits)?;
        }
        parts.set(odf::STYLES, edits.apply(source)?)?;
    }
    let mut local = Vec::new();
    for (index, &page) in model.slides().iter().enumerate() {
        let frames = notes_frames(model.notes_layout(page)?, Some(master), index + 1);
        if !frames.is_empty() {
            local.push((index, frames));
        }
    }
    if local.is_empty() {
        return Ok(());
    }
    let source = parts.text(CONTENT)?;
    let doc = parse(source)?;
    let body = odf::body(doc.root_element(), DocumentApp::Show)?;
    let pages: Vec<_> = odf::units(body, DocumentApp::Show).collect();
    let mut edits = Edits::default();
    for (index, frames) in local {
        add_frames(
            *pages.get(index).ok_or(Error::InvalidSlideIndex)?,
            &frames,
            None,
            &mut edits,
        )?;
    }
    parts.set(CONTENT, edits.apply(source)?)
}

pub(crate) fn build(model: &Model, version: OdfVersion) -> Result<Parts> {
    crate::conversion::presentation::pages(model)?;
    let mut template = odf::blank(DocumentApp::Show, version)?;
    let (head, tail) = template
        .text(CONTENT)?
        .split_once(blank())
        .ok_or(Error::InvalidPackage)?;
    if model.slides().is_empty() {
        template.set(CONTENT, format!("{head}{tail}"))?;
        return Ok(template);
    }
    // Reserve the template's master but leave the first generated page name available.
    let placeholder = blank().replace(r#" draw:name="Slide 1""#, "");
    template.set(CONTENT, format!("{head}{placeholder}{tail}"))?;
    let mut before = Model::default();
    before.begin_slide()?;
    let mut out = template.clone();
    odf::pages::write_properties(&template, &mut out, &before, model)
        .inspect_err(|code| eprintln!("stage=odp_convert_pages code={code:?}"))?;
    if crate::conversion::presentation::styled(model)? {
        // The blank ODP already owns this master. Patch it instead of adding a second definition.
        if model.slide_design().masters.contains_key("Default") {
            let mut design = eoc_model::SlideDesign::default();
            design.masters.insert("Default".into(), Default::default());
            before.set_slide_design(design)?;
        }
        super::design::write(&template, &mut out, &before, model)
            .inspect_err(|code| eprintln!("stage=odp_convert_design code={code:?}"))?;
    }
    odf::pages::write_layout(&mut out, &before, model)
        .inspect_err(|code| eprintln!("stage=odp_convert_layout code={code:?}"))?;
    super::media::write(&mut out, &before, model)?;
    super::transition::write(&mut out, &before, model)?;
    super::transition::sound::write(&mut out, &before, model)?;
    super::animation::write(&mut out, &before, model)?;
    write_notes_frames(&mut out, model)
        .inspect_err(|code| eprintln!("stage=odp_convert_notes_frames code={code:?}"))?;
    super::review::write(&mut out, &before, model)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Conformance, FileFormat, Input, Package};
    use eoc_model::{Capability, Drawing, Object, Shape};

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
        model.replace(id, drawing(2, Shape::Rectangle))?;
        let saved = Package::open(&build(&model, OdfVersion::V1_3)?.encode()?)?
            .1
            .snapshot()?;
        assert_eq!(saved.model().order().len(), 2);
        assert_eq!(
            saved.model().object(saved.model().order()[1])?,
            model.object(id)?
        );
        model.replace(id, drawing(2, Shape::TextBox("\r".into())))?;
        assert!(matches!(
            build(&model, OdfVersion::V1_3),
            Err(Error::Unrepresentable)
        ));
        Ok(())
    }
}
