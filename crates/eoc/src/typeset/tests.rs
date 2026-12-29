use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;

use super::*;
use crate::SelectMode::{Extend, Replace};
use crate::model::{Cell, CellAddress, Format, Model, Object, Style, Table};
use crate::render::{DeviceRect, RenderError::StaleFrame, Viewport};
use crate::text::{Axis, FontIssueKind, Ruby};
use crate::{Layout, SemanticId};

type Result<T = ()> = std::result::Result<T, TypesetError>;
const PX: i64 = EMU_PER_LOGICAL_PX;
const ORIGIN: Point = Point {
    x: (160 * PX) as f64,
    y: (20 * PX) as f64,
};

fn fonts() -> Result<Fonts> {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/Latn/font.ttf"
        ))
        .as_slice(),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/Jpan/font.ttf"
        ))
        .as_slice(),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/Hebr/font.ttf"
        ))
        .as_slice(),
    ] {
        fonts.add_embedded(Arc::from(data))?;
    }
    Ok(fonts)
}

fn style() -> TextStyle {
    TextStyle {
        families: ["EOC-Latn", "EOC-Jpan", "EOC-Hebr"]
            .map(String::from)
            .into(),
        size_emu: 40 * PX,
        ..TextStyle::default()
    }
}

fn open(model: Model) -> Result<(Session<'static>, View)> {
    let mut session = Session::default();
    let document = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new((512 * PX) as u64).unwrap(),
        content_height_emu: NonZeroU64::new((256 * PX) as u64).unwrap(),
    };
    let mut view = session.attach_view(document, layout)?;
    view.set_focused(true);
    Ok((session, view))
}

fn paragraph(value: &str) -> Result<(Session<'static>, View, EditTarget)> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(value.into()))?;
    let (session, view) = open(model)?;
    Ok((session, view, EditTarget::Object(id)))
}

fn scales() -> impl Iterator<Item = (f64, f64)> {
    [1., 1.25, 1.5, 2.]
        .into_iter()
        .flat_map(|system| (25..=400).map(move |zoom| (system, f64::from(zoom) / 100.)))
}

fn point(x: f64, y: f64, scale: f64) -> DevicePoint {
    DevicePoint {
        x: x * scale,
        y: y * scale,
    }
}

fn near(actual: DevicePoint, expected: DevicePoint) {
    assert!((actual.x - expected.x).abs() < 0.001);
    assert!((actual.y - expected.y).abs() < 0.001);
}

#[test]
fn vertical_columns_select_from_the_right_and_project_the_composition_caret() -> Result {
    let (session, mut view, target) = paragraph("日本語中")?;
    let mut fonts = fonts()?;
    let mut para = Paragraph::new(80 * PX, 48 * PX);
    para.vertical = true;
    let version = session.document(view.document())?.snapshot()?.version();
    session.select_text(&mut view, version, target, Position::Grapheme(1), Replace)?;
    let mut ime = session.begin_composition(&mut view, version)?;
    for (system, zoom) in scales() {
        let viewport = Viewport::new(4096, 2048, zoom, system)?;
        let frame = session.frame(&mut view, viewport, &[])?;
        let page = session.typeset(&frame, target, &mut fonts, &style(), &para, ORIGIN)?;
        assert_eq!(page.layout().lines.len(), 2);
        let scale = system * zoom;
        // Each CJK advance is one em. The second column is 48 logical pixels to the left.
        for (x, y, g) in [(140., 26., 0), (140., 66., 1), (90., 26., 2), (90., 94., 4)] {
            assert_eq!(
                page.hit(&session, &view, &frame, point(x, y, scale))?,
                Some(Boundary {
                    grapheme: g,
                    utf8: 3 * g,
                    utf16: g
                })
            );
        }
        let corners = page.candidate_rect(&session, &view, &frame, ime)?.unwrap();
        for (actual, (x, y)) in
            corners
                .into_iter()
                .zip([(112., 59.5), (160., 59.5), (160., 60.5), (112., 60.5)])
        {
            near(actual, point(x, y, scale));
        }
        let caret = page.caret(&session, &view, &frame, 1)?;
        assert_eq!(viewport.project_rect(caret)?, Some(corners));
        page.select(
            &session,
            &mut view,
            &frame,
            point(140., 66., scale),
            Replace,
        )?;
        assert_eq!(session.text_ranges(&view)?[0].focus.grapheme, 1);
        ime = session.begin_composition(&mut view, version)?;
    }
    session.cancel_composition(&mut view, ime)?;
    Ok(())
}

#[test]
fn mixed_directions_keep_ligature_stops_and_cross_line_selection_logical() -> Result {
    let (session, mut view, target) = paragraph("ffiאבA\nאב")?;
    let mut fonts = fonts()?;
    let para = Paragraph::new(320 * PX, 48 * PX);
    for (system, zoom) in scales() {
        let viewport = Viewport::new(4096, 2048, zoom, system)?;
        let scale = system * zoom;
        let frame = session.frame(&mut view, viewport, &[])?;
        let page = session.typeset(&frame, target, &mut fonts, &style(), &para, ORIGIN)?;
        let first = &page.layout().lines[0].clusters;
        assert_eq!(first[0].graphemes, 0..3);
        assert_eq!(first[0].glyphs.len(), 1);
        assert_eq!(first[1].graphemes, 4..5);
        assert_eq!(first[2].graphemes, 3..4);
        // The ffi fixture advances 946 units per 1000 em. Its internal stops are at thirds.
        for (x, y, g, byte) in [
            (172.6, 40., 1, 1),
            (185.2, 40., 2, 2),
            (200., 40., 5, 7),
            (218., 40., 4, 5),
            (162., 92., 9, 13),
            (182., 92., 8, 11),
            (204., 92., 7, 9),
        ] {
            let hit = page
                .hit(&session, &view, &frame, point(x, y, scale))?
                .unwrap();
            assert_eq!(
                hit,
                Boundary {
                    grapheme: g,
                    utf8: byte,
                    utf16: g
                }
            );
        }
        let caret = page.caret(&session, &view, &frame, 1)?;
        let center = Point {
            x: caret.left.midpoint(caret.right),
            y: caret.top.midpoint(caret.bottom),
        };
        near(
            viewport.project(center)?.unwrap(),
            point(160. + 40. * 0.946 / 3., 44., scale),
        );
        page.select(
            &session,
            &mut view,
            &frame,
            point(185.2, 40., scale),
            Replace,
        )?;
        let frame = session.frame(&mut view, viewport, &[])?;
        let page = session.typeset(&frame, target, &mut fonts, &style(), &para, ORIGIN)?;
        page.select(&session, &mut view, &frame, point(182., 92., scale), Extend)?;
        assert_eq!(session.selected_text(&view)?, ["iאבA\nא"]);
    }
    Ok(())
}

#[test]
fn blank_lines_have_one_hit_stop_and_semantic_bounds_in_their_own_row() -> Result {
    let (session, mut view, target) = paragraph("\r\n")?;
    let mut fonts = fonts()?;
    let frame = session.frame(&mut view, Viewport::new(512, 256, 1., 1.)?, &[])?;
    let para = Paragraph::new(320 * PX, 48 * PX);
    let page = session.typeset(&frame, target, &mut fonts, &style(), &para, ORIGIN)?;
    assert_eq!(page.key(), frame.key());
    assert_eq!(page.origin(), ORIGIN);
    assert_eq!(page.target(), target);
    let bounds = page.bounds(&session, &view, &frame)?;
    let tree = session.semantics(&view, &frame, bounds)?;
    let node = tree
        .nodes
        .iter()
        .find(|n| n.id == SemanticId::Target(target))
        .unwrap();
    assert_eq!(
        node.bounds,
        [
            DeviceRect {
                x: 160,
                y: 20,
                width: 1,
                height: 48
            },
            DeviceRect {
                x: 160,
                y: 68,
                width: 1,
                height: 48
            }
        ]
    );
    assert_eq!(
        page.hit(&session, &view, &frame, point(161., 68., 1.))?,
        None
    );
    assert_eq!(
        page.hit(&session, &view, &frame, point(160.5, 20., 1.))?
            .unwrap()
            .grapheme,
        0
    );
    assert_eq!(
        page.caret(&session, &view, &frame, 2),
        Err(RenderError::InvalidSelection)
    );
    page.select(&session, &mut view, &frame, point(160.5, 68., 1.), Replace)?;
    assert_eq!(
        session.text_ranges(&view)?[0].focus,
        Boundary {
            grapheme: 1,
            utf8: 2,
            utf16: 2
        }
    );
    Ok(())
}

#[test]
fn direct_and_inherited_styles_shape_without_replacing_a_missing_declaration() -> Result {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("ffi中".into()))?;
    let parent = model.insert_style(Style {
        format: Format {
            font_family: Some("EOC-Latn".into()),
            font_size_hundredths_pt: NonZeroU32::new(3000),
            bold: Some(false),
            italic: Some(false),
            ..Format::default()
        },
        ..Style::default()
    })?;
    let child = model.insert_style(Style {
        parent: Some(parent),
        ..Style::default()
    })?;
    model.set_style(id, Some(child))?;
    model.set_text_format(
        id,
        0..1,
        Format {
            color_rgb: Some([1, 2, 3]),
            ..Format::default()
        },
    )?;
    model.set_text_format(
        id,
        3..6,
        Format {
            font_family: Some("EOC-Absent".into()),
            font_size_hundredths_pt: NonZeroU32::new(1875),
            bold: Some(true),
            italic: Some(true),
            ..Format::default()
        },
    )?;
    let target = EditTarget::Object(id);
    let declarations = model.text_formats(id)?.to_vec();
    let mut base = style();
    base.style.weight = 900;
    base.style.italic = true;
    base.axes = vec![
        Axis {
            tag: *b"wght",
            value: 900.,
        },
        Axis {
            tag: *b"slnt",
            value: -10.,
        },
        Axis {
            tag: *b"wdth",
            value: 100.,
        },
    ];
    let applied = styled_ranges(&base, model.layout_formats(target)?);
    assert_eq!(applied.len(), 2);
    assert_eq!(applied[0].bytes, 0..3);
    assert_eq!(applied[0].style.style.weight, 400);
    assert!(!applied[0].style.style.italic);
    assert_eq!(applied[0].style.axes, [base.axes[2]]);
    assert_eq!(applied[1].style.style.weight, 700);
    assert!(applied[1].style.style.italic);
    assert_eq!(applied[1].style.families[0], "EOC-Absent");
    let (session, mut view) = open(model)?;
    let mut fonts = fonts()?;
    let frame = session.frame(&mut view, Viewport::new(512, 256, 1., 1.)?, &[])?;
    let para = Paragraph::new(320 * PX, 48 * PX);
    let page = session.typeset(&frame, target, &mut fonts, &base, &para, ORIGIN)?;
    let line = &page.layout().lines[0];
    assert_eq!(line.clusters.len(), 2);
    assert_eq!(line.clusters[0].graphemes, 0..3);
    assert_eq!(line.clusters[0].size_emu, 40 * PX);
    assert_eq!(line.clusters[1].size_emu, 25 * PX);
    assert!(
        page.layout()
            .issues
            .iter()
            .any(|issue| issue.kind == FontIssueKind::MissingFont
                && issue.requested.as_deref() == Some("EOC-Absent")
                && issue.bytes == (3..6))
    );
    let snapshot = session.document(view.document())?.snapshot()?;
    assert_eq!(snapshot.version(), frame.key().version);
    assert_eq!(snapshot.model().text_formats(id)?, declarations);
    assert_eq!(snapshot.model().object_style(id)?, Some(child));
    Ok(())
}

#[test]
fn cell_style_applies_to_the_anchor_and_ruby_is_not_an_edit_target() -> Result {
    let mut model = Model::default();
    let id = model.insert_style(Style {
        format: Format {
            font_family: Some("EOC-Jpan".into()),
            font_size_hundredths_pt: NonZeroU32::new(1500),
            ..Format::default()
        },
        ..Style::default()
    })?;
    let mut table = Table::new(1, 2).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "日".into(),
                style: Some(id),
                column_span: 2,
                ..Cell::default()
            },
        )
        .unwrap();
    let table = model.insert(Object::Table(table))?;
    let address = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let target = EditTarget::Cell(address);
    let (session, mut view) = open(model)?;
    let mut fonts = fonts()?;
    let frame = session.frame(&mut view, Viewport::new(512, 256, 1., 1.)?, &[])?;
    let mut para = Paragraph::new(320 * PX, 48 * PX);
    para.ruby.push(Ruby {
        bytes: 0..3,
        text: "あ".into(),
        style: TextStyle {
            size_emu: 10 * PX,
            ..style()
        },
    });
    let page = session.typeset(&frame, target, &mut fonts, &style(), &para, ORIGIN)?;
    let line = &page.layout().lines[0];
    assert_eq!(line.clusters[0].size_emu, 20 * PX);
    assert_eq!(line.ruby.len(), 1);
    let bounds = page.bounds(&session, &view, &frame)?;
    assert_eq!(bounds.len(), 1);
    assert_eq!(bounds[0].0, target);
    let rect = bounds[0].1;
    assert_eq!(rect.bottom - rect.top, (48 * PX) as f64);
    let annotation = point(170., rect.top / PX as f64 - 2., 1.);
    assert_eq!(page.hit(&session, &view, &frame, annotation)?, None);
    let covered = EditTarget::Cell(CellAddress {
        column: 1,
        ..address
    });
    assert!(matches!(
        session.typeset(&frame, covered, &mut fonts, &style(), &para, ORIGIN),
        Err(TypesetError::Model(_))
    ));
    let base = point(176., rect.top / PX as f64 + 10., 1.);
    page.select(&session, &mut view, &frame, base, Replace)?;
    let selection = session.text_ranges(&view)?;
    assert_eq!(selection[0].target, target);
    assert_eq!(selection[0].focus.grapheme, 1);
    Ok(())
}

#[test]
fn stale_generation_resources_and_revision_cannot_retarget_or_cancel_ime() -> Result {
    let (mut session, mut view, target) = paragraph("e\u{301}中")?;
    let mut fonts = fonts()?;
    let viewport = Viewport::new(512, 256, 1., 1.)?;
    let para = Paragraph::new(320 * PX, 48 * PX);
    let initial = session.frame(&mut view, viewport, &[])?;
    let page = session.typeset(&initial, target, &mut fonts, &style(), &para, ORIGIN)?;
    let at = point(178., 36., 1.);
    page.select(&session, &mut view, &initial, at, Replace)?;
    let selection = session.text_ranges(&view)?;
    assert_eq!(
        selection[0].focus,
        Boundary {
            grapheme: 1,
            utf8: 3,
            utf16: 2
        }
    );
    let ime = session.begin_composition(&mut view, initial.key().version)?;
    session.update_composition(&mut view, ime, "あ")?;
    let current = session.frame(&mut view, viewport, &[])?;
    for frame in [&initial, &current] {
        assert_eq!(page.hit(&session, &view, frame, at), Err(StaleFrame));
        assert_eq!(
            page.select(&session, &mut view, frame, at, Replace),
            Err(StaleFrame)
        );
        assert_eq!(
            page.candidate_rect(&session, &view, frame, ime),
            Err(StaleFrame)
        );
        assert_eq!(page.bounds(&session, &view, frame), Err(StaleFrame));
    }
    let page = session.typeset(&current, target, &mut fonts, &style(), &para, ORIGIN)?;
    assert!(
        page.candidate_rect(&session, &view, &current, ime)?
            .is_some()
    );
    session.resources_changed()?;
    assert_eq!(
        page.select(&session, &mut view, &current, at, Replace),
        Err(StaleFrame)
    );
    assert_eq!(
        session
            .typeset(&current, target, &mut fonts, &style(), &para, ORIGIN)
            .unwrap_err(),
        TypesetError::Render(StaleFrame)
    );
    assert_eq!(session.text_ranges(&view)?, selection);
    assert_eq!(view.preedit(), Some("あ"));
    let fresh = session.frame(&mut view, viewport, &[])?;
    let page = session.typeset(&fresh, target, &mut fonts, &style(), &para, ORIGIN)?;
    session
        .document(view.document())?
        .edit(fresh.key().version, |draft| {
            draft.replace(target.object(), Object::Paragraph("A".into()))
        })?;
    assert_eq!(
        page.select(&session, &mut view, &fresh, at, Replace),
        Err(StaleFrame)
    );
    assert!(matches!(
        session.typeset(&fresh, target, &mut fonts, &style(), &para, ORIGIN),
        Err(TypesetError::Model(ModelError::StaleRevision { .. }))
    ));
    assert_eq!(view.preedit(), Some("あ"));
    Ok(())
}
