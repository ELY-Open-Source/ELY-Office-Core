use eoc_model::{
    Capability, Drawing, Object, PaperPlaceholder,
    PlaceholderKind::{Body, SlideImage},
    Shape, SlidePaper, SlideRect, SlideSetup, SlideSize,
};

use super::*;
use crate::{FileFormat, Input, OdfVersion, Package, odf, slides, textbox};

fn odp() -> Result<eoc_model::Snapshot> {
    let mut parts = odf::blank(DocumentApp::Show, OdfVersion::V1_4)?;
    let extra = r#"<draw:page draw:name="Slide 2" draw:master-page-name="Default">
<draw:frame svg:x="-1pt" svg:y="1cm" svg:width="2cm" svg:height="3cm">
<draw:text-box><text:p><text:s/>初版往返校验文本&lt;&amp;&gt;&quot;&apos;<text:tab/><text:line-break/>EOC<text:s text:c="2"/></text:p></draw:text-box>
</draw:frame>
<draw:frame svg:x="1pt" svg:y="-1pt" svg:width="3cm" svg:height="1cm">
<draw:text-box><text:p/></draw:text-box></draw:frame></draw:page>
<draw:page draw:name="Slide 3" draw:master-page-name="Default">
<draw:frame svg:width="1cm" svg:height="1cm">
<draw:text-box><text:p>修订后往返校验文本</text:p></draw:text-box></draw:frame></draw:page>
</office:presentation>"#;
    parts.set(
        odf::CONTENT,
        parts
            .text(odf::CONTENT)?
            .replace("</office:presentation>", extra),
    )?;
    Ok(Package::open(&parts.encode()?)?.1.snapshot()?)
}

#[test]
fn odp_empty_slide_and_ordered_boxes_reopen_and_edit_in_both_classes() -> Result<()> {
    let source = odp()?;
    let original = source.model();
    assert_eq!(original.slides().len(), 3);
    assert_eq!(original.order().len(), 3);
    assert_eq!(
        textbox(original, original.order()[0])?,
        (
            (-12700, 360000, 720000, 1080000),
            " 初版往返校验文本<&>\"'\t\nEOC  "
        )
    );
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = build(original, class)?.encode()?;
        let (package, doc) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Pptx(class)));
        let initial = doc.snapshot()?;
        let loaded = initial.model();
        assert_eq!(loaded.slides().len(), 3);
        assert_eq!(loaded.order().len(), 3);
        for (index, page) in [1, 1, 2].into_iter().enumerate() {
            let id = loaded.order()[index];
            assert_eq!(loaded.slide_of(id)?, Some(loaded.slides()[page]));
            assert_eq!(loaded.capability(id)?, Capability::Editable);
            assert_eq!(
                loaded.object(id)?,
                original.object(original.order()[index])?
            );
        }
        let edited = doc.edit(initial.version(), |tx| {
            let id = loaded.order()[0];
            let Object::Drawing(mut drawing) = loaded.object(id)?.clone() else {
                unreachable!()
            };
            drawing.shape = Shape::TextBox(" 修订后往返校验文本\r\n<&>\t ".into());
            tx.replace(id, Object::Drawing(drawing))
        })?;
        let saved = package.encode(&edited)?;
        let result = Package::open(&saved)?.1.snapshot()?;
        assert_eq!(result.model().order().len(), 3);
        for (&old, &new) in edited.model().order().iter().zip(result.model().order()) {
            assert_eq!(edited.model().object(old)?, result.model().object(new)?);
        }
    }
    Ok(())
}

#[test]
fn changing_pptx_class_follows_the_current_slide_and_shape_order() -> Result<()> {
    let source = odp()?;
    let input = build(source.model(), Conformance::Strict)?.encode()?;
    let (_, doc) = Package::open(&input)?;
    let initial = doc.snapshot()?;
    let pages = initial.model().slides();
    let ids = initial.model().order();
    let moved = doc.edit(initial.version(), |tx| {
        tx.remove_slide(pages[0])?;
        tx.move_slide(pages[2], 0)?;
        tx.move_to(ids[0], 2)
    })?;
    let output = build(moved.model(), Conformance::Transitional)?.encode()?;
    let (package, result) = Package::open(&output)?;
    assert_eq!(
        package.input(),
        Input::Document(FileFormat::Pptx(Conformance::Transitional))
    );
    let loaded = result.snapshot()?;
    let model = loaded.model();
    assert_eq!(model.slides().len(), 2);
    assert_eq!(model.order().len(), 3);
    for (i, page) in [0, 1, 1].into_iter().enumerate() {
        let id = model.order()[i];
        assert_eq!(model.slide_of(id)?, Some(model.slides()[page]));
        assert_eq!(model.object(id)?, initial.model().object(ids[2 - i])?);
    }
    Ok(())
}

#[test]
fn converted_slide_parts_share_the_layout_and_keep_unique_shape_ids() -> Result<()> {
    let source = odp()?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let out = Parts::read(&build(source.model(), class)?.encode()?)?;
        let book = Opc::open(&out)?;
        let types = parse(book.xml(TYPES)?)?;
        let paths = slides::paths(&book)?;
        assert_eq!(paths, [path(1), path(2), path(3)]);
        for (name, ids) in paths
            .iter()
            .zip([&["1"][..], &["1", "2", "3"], &["1", "2"]])
        {
            assert_eq!(
                opc::declaration(types.root_element(), name)?.attribute("ContentType"),
                Some("application/vnd.openxmlformats-officedocument.presentationml.slide+xml")
            );
            assert_eq!(
                book.single_related(name, "slideLayout")?.as_deref(),
                Some("ppt/slideLayouts/slideLayout1.xml")
            );
            let slide = parse(book.xml(name)?)?;
            let actual: Vec<_> = slide
                .descendants()
                .filter(|n| n.has_tag_name((class.presentation(), "cNvPr")))
                .filter_map(|n| n.attribute("id"))
                .collect();
            assert_eq!(actual, ids);
        }
    }
    Ok(())
}

#[test]
fn empty_deck_has_no_phantom_slide_or_stale_relationship() -> Result<()> {
    let parts = build(&Model::default(), Conformance::Strict)?;
    assert!(!parts.names().any(|name| name.starts_with("ppt/slides/")));
    assert!(!parts.text(TYPES)?.contains("ppt/slides/"));
    let book = Opc::open(&parts)?;
    assert_eq!(book.single_related(book.main, "slide")?, None);
    let reloaded = Package::open(&parts.encode()?)?.1.snapshot()?;
    assert!(reloaded.model().slides().is_empty());
    Ok(())
}

#[test]
fn one_blank_slide_keeps_the_standard_parts() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let class = Conformance::Transitional;
    let blank = opc::blank(DocumentApp::Show, class)?;
    let parts = build(&model, class)?;
    assert!(parts.names().eq(blank.names()));
    for name in blank.names() {
        assert_eq!(parts.bytes(name)?, blank.bytes(name)?);
    }
    Ok(())
}

const NOTES_SIZE: SlideSize = SlideSize {
    width_emu: 7_010_003,
    height_emu: 10_202_005,
};

fn notes_master() -> SlidePaper {
    let slot = |x, y, w, h| PaperPlaceholder {
        frame: Some(SlideRect {
            left_emu: x,
            top_emu: y,
            width_emu: w,
            height_emu: h,
        }),
        ..Default::default()
    };
    SlidePaper {
        fields: [
            (SlideImage, slot(300_001, 700_002, 6_000_003, 3_000_004)),
            (Body, slot(450_005, 4_800_006, 5_500_007, 4_900_008)),
        ]
        .into(),
        ..Default::default()
    }
}

#[test]
fn custom_notes_frames_follow_reordered_pages_even_when_one_override_has_no_text() -> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let b = model.begin_slide()?;
    let c = model.begin_slide()?;
    model.set_slide_setup(SlideSetup {
        first_number: 13,
        notes_size: Some(NOTES_SIZE),
    })?;
    model.record_paper_masters(notes_master(), SlidePaper::default())?;
    let mut image = notes_master();
    image
        .fields
        .get_mut(&SlideImage)
        .unwrap()
        .frame
        .as_mut()
        .unwrap()
        .left_emu = 100_023;
    let mut body = notes_master();
    body.fields
        .get_mut(&Body)
        .unwrap()
        .frame
        .as_mut()
        .unwrap()
        .width_emu = 4_000_021;
    model.record_notes_layout(a, image.into())?;
    model.record_notes_layout(b, body.into())?;
    model.set_slide_notes(b, "EOC".into())?;
    model.set_slide_notes(c, "2026".into())?;
    model.move_slide(c, 0)?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = build(&model, class)?;
        let book = Opc::open(&parts)?;
        let master = book
            .single_related(book.main, "notesMaster")?
            .ok_or(Error::InvalidPackage)?;
        let slides = slides::paths(&book)?;
        for (path, count) in slides.iter().zip([0, 1, 1]) {
            let notes = book
                .single_related(path, "notesSlide")?
                .ok_or(Error::InvalidPackage)?;
            assert_eq!(
                book.single_related(&notes, "notesMaster")?.as_ref(),
                Some(&master)
            );
            assert_eq!(book.single_related(&notes, "slide")?.as_ref(), Some(path));
            let xml = parse(book.xml(&notes)?)?;
            assert_eq!(
                xml.descendants()
                    .filter(|n| n.has_tag_name((class.drawing(), "xfrm")))
                    .count(),
                count
            );
        }
        let (package, doc) = Package::open(&parts.encode()?)?;
        let snapshot = doc.snapshot()?;
        let loaded = snapshot.model();
        assert_eq!(loaded.slide_setup(), model.slide_setup());
        assert_eq!(loaded.notes_master(), model.notes_master());
        assert_eq!(loaded.slides().len(), 3);
        for (&source, &page) in model.slides().iter().zip(loaded.slides()) {
            assert_eq!(loaded.notes_layout(page)?, model.notes_layout(source)?);
            assert_eq!(loaded.slide_notes(page)?, model.slide_notes(source)?);
        }
        let selection = [loaded.slides()[2], loaded.slides()[1]];
        let plan = package.plan_slide_range(
            &snapshot,
            &selection,
            FileFormat::Pptx(class),
            Default::default(),
        )?;
        assert!(plan.dependencies().is_empty());
        let selected = Package::open(&plan.encode()?)?.1.snapshot()?;
        let result = selected.model();
        assert_eq!(result.slide_setup(), model.slide_setup());
        assert_eq!(result.notes_master(), model.notes_master());
        assert_eq!(result.slides().len(), selection.len());
        for (source, &page) in selection.into_iter().zip(result.slides()) {
            assert_eq!(result.notes_layout(page)?, loaded.notes_layout(source)?);
            assert_eq!(result.slide_notes(page)?, "");
        }
    }
    Ok(())
}

#[test]
fn notes_master_without_any_notes_text_survives_both_classes() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let mut paper = notes_master();
    paper.size = Some(NOTES_SIZE);
    model.record_paper_masters(paper, SlidePaper::default())?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = build(&model, class)?;
        let book = Opc::open(&parts)?;
        assert!(book.single_related(book.main, "notesMaster")?.is_some());
        assert!(book.single_related(&path(1), "notesSlide")?.is_none());
        let snapshot = Package::open(&parts.encode()?)?.1.snapshot()?;
        let loaded = snapshot.model();
        let page = loaded.slides()[0];
        assert_eq!(loaded.slide_setup().notes_size, Some(NOTES_SIZE));
        assert_eq!(loaded.notes_master(), &notes_master());
        assert_eq!(loaded.notes_layout(page)?, loaded.notes_master());
        assert_eq!(loaded.slide_notes(page)?, "");
    }
    Ok(())
}

#[test]
fn incompatible_notes_paper_sizes_and_unsupported_fields_are_refused() -> Result<()> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    model.set_slide_setup(SlideSetup {
        first_number: 1,
        notes_size: Some(NOTES_SIZE),
    })?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut paper = notes_master();
        paper.size = Some(SlideSize {
            width_emu: 6_000_001,
            ..NOTES_SIZE
        });
        model.record_notes_layout(page, paper.into())?;
        assert!(matches!(build(&model, class), Err(Error::Unrepresentable)));
        let mut paper = notes_master();
        paper.fields.get_mut(&Body).unwrap().visibility = Some(false);
        model.record_notes_layout(page, paper.into())?;
        assert!(matches!(build(&model, class), Err(Error::Unrepresentable)));
    }
    Ok(())
}

#[test]
fn invalid_shapes_and_oversized_decks_are_refused() -> Result<()> {
    let class = Conformance::Strict;
    let blank = opc::blank(DocumentApp::Show, class)?;
    assert_eq!(
        index(&blank, &mut blank.clone(), usize::MAX),
        Err(Error::Limit)
    );
    let mut model = Model::default();
    model.begin_slide()?;
    let id = model.insert(Object::Paragraph("EOC".into()))?;
    assert!(matches!(build(&model, class), Err(Error::Unrepresentable)));
    let mut drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1,
        height_emu: 1,
        shape: Shape::Ellipse,
    };
    model.replace(id, Object::Drawing(drawing.clone()))?;
    let snapshot = Package::open(&build(&model, class)?.encode()?)?
        .1
        .snapshot()?;
    let saved = snapshot.model();
    assert_eq!(saved.order().len(), 1);
    assert_eq!(saved.object(saved.order()[0])?, model.object(id)?);
    drawing.shape = Shape::TextBox("\0".into());
    model.replace(id, Object::Drawing(drawing))?;
    assert!(matches!(build(&model, class), Err(Error::Unrepresentable)));
    assert!(matches!(
        model.replace(
            id,
            Object::Drawing(Drawing {
                left_emu: i64::MIN,
                top_emu: 0,
                width_emu: 1,
                height_emu: 1,
                shape: Shape::TextBox("EOC".into())
            })
        ),
        Err(eoc_model::ModelError::InvalidLocation)
    ));
    Ok(())
}
