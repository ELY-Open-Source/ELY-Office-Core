use std::num::{NonZeroU32, NonZeroU64};

use eoc::model::{DocumentId, Equation, NamedStyle, Object, Style, StyleKind};
use eoc::render::{
    DisplayList, EMU_PER_LOGICAL_PX as PX, Point, Rect, RenderError::StaleFrame, Viewport,
};
use eoc::text::{Paragraph, TextStyle};
use eoc::{
    Conformance::{Strict, Transitional},
    EditTarget, FileError,
    FileFormat::{Docx, Odt},
    Input, Layout,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    Role, SaveTarget,
    SemanticAction::{Focus, ReplaceText, SelectText},
    SemanticId::{Document, Target},
    Session, TypesetError, View,
};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const PAGE: Layout = Layout {
    content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
    content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
};

fn fraction(denominator: &str) -> Equation {
    Equation::Fraction {
        numerator: Equation::Atom("1".into()).into(),
        denominator: Equation::Atom(denominator.into()).into(),
    }
}

fn inspect(
    session: &Session<'_>,
    id: DocumentId,
    level: u32,
    denominator: &str,
) -> Result<(View, DisplayList, u32), TypesetError> {
    let mut view = session.attach_view(id, PAGE)?;
    let bound = session.bind_view(&view)?;
    let model = bound.snapshot().model();
    let &[heading, formula, body] = model.order() else {
        panic!()
    };
    let parent = model.style_by_key("EOC1").unwrap();
    let child = model.style_by_key("EOC2").unwrap();
    assert_eq!(model.object_style(heading)?, Some(child));
    assert_eq!(model.style(child)?.parent, Some(parent));
    assert_eq!(
        model.named_style(child)?.unwrap().paragraph.heading_level,
        None
    );
    assert_eq!(model.paragraph_format(heading)?.heading_level, None);
    assert_eq!(
        model.resolved_paragraph(heading)?.0.heading_level,
        NonZeroU32::new(level)
    );
    assert_eq!(
        model.object(formula)?,
        &Object::Equation(fraction(denominator))
    );

    let mut fonts = session.document_fonts(id)?;
    fonts.add_embedded(LATN.into())?;
    let style = TextStyle::default();
    let viewport = Viewport::new(320, 240, 1., 1.)?;
    let frame = session.frame_with_fonts(&mut view, viewport, &[], &mut fonts)?;
    let title = EditTarget::Object(heading);
    let math = EditTarget::Object(formula);
    let text = session.typeset(
        &frame,
        title,
        &mut fonts,
        &style,
        &Paragraph::new(280 * PX, 24 * PX),
        Point::from_emu(8 * PX, 8 * PX)?,
    )?;
    let mut bounds = text.bounds(session, &view, &frame)?.to_vec();
    let layout = bound.layout_equation(formula, &mut fonts, &style)?;
    let denominator_box = layout.bounds(&[1]).unwrap();
    assert_eq!(
        layout
            .hit_test_emu(
                denominator_box.left_emu + denominator_box.width_emu / 2,
                denominator_box.top_emu + denominator_box.height_emu / 2,
            )
            .unwrap(),
        [1]
    );
    let rect = Rect::from_emu(
        8 * PX,
        48 * PX,
        layout.width_emu().try_into().unwrap(),
        layout.height_emu().try_into().unwrap(),
    )?;
    let area = viewport.device_bounds(rect).unwrap();
    bounds.push((math, rect));
    let tree = session.semantics(&view, &frame, &bounds)?;
    let [root, first, second, last] = tree.nodes.as_slice() else {
        panic!()
    };
    assert_eq!(root.id, Document(id));
    assert_eq!(first.id, Target(title));
    assert_eq!(first.parent, Some(root.id));
    assert_eq!(first.role, Role::Heading(NonZeroU32::new(level).unwrap()));
    assert_eq!(first.actions, [Focus, SelectText, ReplaceText]);
    assert_eq!(first.name, "EOC");
    assert_eq!(first.text.as_ref().unwrap().focus.utf8, "EOC".len());
    assert_eq!(first.bounds.len(), 1);
    assert_eq!(second.id, Target(math));
    assert_eq!(second.parent, Some(root.id));
    assert_eq!(second.role, Role::Equation);
    assert_eq!(second.actions, [Focus]);
    assert!(second.text.is_none());
    assert_eq!(second.bounds, [area]);
    assert_eq!(last.id, Target(EditTarget::Object(body)));
    assert_eq!(last.role, Role::Paragraph);
    assert_eq!(last.name, "3");

    session.focus_target(&mut view, frame.key(), math)?;
    assert_eq!(
        session.semantics(&view, &frame, &bounds).unwrap_err(),
        StaleFrame
    );
    let focused = session.frame_with_fonts(&mut view, viewport, &[], &mut fonts)?;
    let current = session.semantics(&view, &focused, &[(math, rect)])?;
    assert_eq!(current.nodes[2].id, Target(math));
    assert!(current.nodes[2].focused && current.nodes[2].selected);
    assert_eq!(current.nodes.iter().filter(|n| n.focused).count(), 1);
    assert!(current.selection.is_empty());
    Ok((view, focused, area.width))
}

#[test]
fn reopened_documents_expose_inherited_headings_and_focusable_equations_after_edits()
-> Result<(), FileError> {
    for format in [
        Docx(Strict),
        Docx(Transitional),
        Odt(V1_2),
        Odt(V1_3),
        Odt(V1_4),
        Odt(V1_4Extended),
    ] {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let heading = blank.model().order()[0];
        let initial = doc.edit(blank.version(), |tx| {
            let mut parent = NamedStyle::new("EOC1", StyleKind::Paragraph);
            parent.paragraph.heading_level = NonZeroU32::new(2);
            let base = tx.insert_named_style(parent, Style::default())?;
            let child = tx.insert_named_style(
                NamedStyle::new("EOC2", StyleKind::Paragraph),
                Style {
                    parent: Some(base),
                    ..Default::default()
                },
            )?;
            tx.replace(heading, Object::Paragraph("EOC".into()))?;
            tx.set_style(heading, Some(child))?;
            tx.insert(Object::Equation(fraction("2")))?;
            tx.insert(Object::Paragraph("3".into())).map(drop)
        })?;
        let bytes = session.encode(&initial, SaveTarget::NewFile)?;
        let opened = session.open_bytes(&bytes)?;
        assert_eq!(session.input(opened)?, Input::Document(format));
        let (view, frame, width) = inspect(&session, opened, 2, "2").unwrap();
        let doc = session.document(opened)?;
        let before = doc.snapshot()?;
        let model = before.model();
        let parent = model.style_by_key("EOC1").unwrap();
        let mut name = model.named_style(parent)?.unwrap().clone();
        name.paragraph.heading_level = NonZeroU32::new(3);
        let changed = doc.edit(before.version(), |tx| {
            tx.update_named_style(parent, name, model.style(parent)?.clone())?;
            tx.replace_equation_part(model.order()[1], &[1], Equation::Atom("2222".into()))
        })?;
        assert_eq!(
            session.semantics(&view, &frame, &[]).unwrap_err(),
            StaleFrame
        );
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        let revised = session.open_bytes(&bytes)?;
        assert_eq!(session.input(revised)?, Input::Document(format));
        let (_, _, new_width) = inspect(&session, revised, 3, "2222").unwrap();
        assert!(new_width > width);
    }
    Ok(())
}
