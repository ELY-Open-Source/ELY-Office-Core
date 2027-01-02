use eoc::{
    Layout, Session, View,
    model::{
        CalculatedValue, Cell, CellAddress, CellRange, Chart, ChartKind, Equation, Format, Model,
        ModelError, Object, ObjectId, Series, Style, Table,
    },
    render::{EMU_PER_PT, RenderError, Viewport, chart, math},
    text::{Fonts, TextStyle},
};
use std::num::{NonZeroU32, NonZeroU64};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const COLOR: [u8; 4] = [39, 71, 192, 255];
const PATH: &[usize] = &[2, 1, 0, 0, 0, 1];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    fonts
}

fn source(first: &str) -> Object {
    let mut table = Table::new(3, 2).unwrap();
    for (row, pair) in [["x", first], ["y", "6"], ["z", "8"]]
        .into_iter()
        .enumerate()
    {
        for (column, text) in pair.into_iter().enumerate() {
            let cell = Cell {
                text: text.into(),
                ..Cell::default()
            };
            table.set(row as u32, column as u32, cell).unwrap();
        }
    }
    Object::Table(table)
}

fn atom(text: &str) -> Equation {
    Equation::Atom(text.into())
}

fn equation() -> Equation {
    let square = Equation::Power {
        base: atom("x").into(),
        exponent: atom("2").into(),
    };
    let matrix = Equation::Matrix(vec![vec![square, atom("3")], vec![atom("4"), atom("5")]]);
    let group = Equation::Delimiter {
        open: "(".into(),
        close: ")".into(),
        body: matrix.into(),
    };
    let fraction = Equation::Fraction {
        numerator: group.into(),
        denominator: atom("g").into(),
    };
    Equation::Row(vec![
        atom("x"),
        atom("="),
        Equation::Radical {
            degree: Some(atom("3").into()),
            radicand: fraction.into(),
        },
    ])
}

fn open() -> Result<(Session<'static>, View, ObjectId, ObjectId, ObjectId), RenderError> {
    let mut model = Model::default();
    let table = model.insert(source("2"))?;
    let column = |first_column| CellRange {
        table,
        first_column,
        first_row: 0,
        column_count: 1,
        row_count: 3,
    };
    let mut series = Series::new("n".into(), ChartKind::Column, column(1));
    series.categories = Some(column(0));
    let graph = model.insert(Object::Chart(Chart::new("n".into(), vec![series])))?;
    let formula = model.insert(Object::Equation(equation()))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let view = session.attach_view(
        id,
        Layout {
            content_width_emu: NonZeroU64::new(4_572_000).unwrap(),
            content_height_emu: NonZeroU64::new(3_048_000).unwrap(),
        },
    )?;
    Ok((session, view, table, graph, formula))
}

#[test]
fn two_views_rebind_to_calculation_and_source_changes_while_old_chart_pixels_stay_readable()
-> Result<(), RenderError> {
    let (session, mut first, table, graph, _) = open()?;
    let mut second = session.attach_view(
        first.document(),
        Layout {
            content_width_emu: first.layout().content_height_emu,
            ..first.layout()
        },
    )?;
    let mut fonts = fonts();
    let style = TextStyle::default();
    let a = session.bind_view(&first)?;
    let b = session.bind_view(&second)?;
    assert!(session.is_current(&first, &a)? && session.is_current(&second, &b)?);
    assert!(!session.is_current(&first, &b)?);
    let viewport = Viewport::new(480, 320, 1., 1.)?;
    let frame_a = session.frame(&mut first, viewport, &[])?;
    let frame_b = session.frame(&mut second, viewport, &[])?;
    let before = chart::layout(a.snapshot(), graph, &mut fonts, &style, 480, 320)?;
    let peer = chart::layout(b.snapshot(), graph, &mut fonts, &style, 320, 320)?;
    assert_eq!(before.data().version, frame_a.key().version);
    assert_eq!(peer.data().version, frame_b.key().version);
    assert_eq!(before.data(), peer.data());
    assert_ne!(before.plot(), peer.plot());
    let original = before.paint()?;
    let old_peer = peer.paint()?;
    let doc = session.document(first.document())?;
    let address = CellAddress {
        table,
        row: 0,
        column: 1,
    };
    let ticket = doc.begin_calculation(before.data().version)?;
    let fresh = doc.publish_calculation(ticket, [(address, CalculatedValue::Number(7.))])?;
    assert!(!session.is_current(&first, &a)? && !session.is_current(&second, &b)?);
    assert_eq!(
        session.check_frame(&first, frame_a.key()),
        Err(RenderError::StaleFrame)
    );
    assert_eq!(
        session.check_frame(&second, frame_b.key()),
        Err(RenderError::StaleFrame)
    );
    let current = session.bind_view(&first)?;
    let next = chart::layout(current.snapshot(), graph, &mut fonts, &style, 480, 320)?;
    assert_eq!(next.data().version, fresh.version());
    assert_eq!(next.data().version.revision, before.data().version.revision);
    assert!(next.data().version.calculation > before.data().version.calculation);
    assert_eq!(next.data().series[0].values[0], Some(7.));
    let p = next.points()[0];
    assert_eq!(before.hit_test(p.position.x, p.position.y), None);
    assert_eq!(
        next.hit_test(p.position.x, p.position.y),
        Some(chart::ChartHit {
            series: 0,
            point: Some(0)
        })
    );
    let index = p.position.y as usize * 480 + p.position.x as usize;
    assert_eq!(next.paint()?.rgba.as_chunks::<4>().0[index], p.rgba);
    assert_ne!(original.rgba.as_chunks::<4>().0[index], p.rgba);
    let edited = doc.edit(fresh.version(), |tx| tx.replace(table, source("1")))?;
    let rebound = session.bind_view(&second)?;
    let latest = chart::layout(rebound.snapshot(), graph, &mut fonts, &style, 480, 320)?;
    assert_eq!(latest.data().version, edited.version());
    assert_eq!(latest.data().series[0].values[0], Some(1.));
    assert_eq!(latest.hit_test(p.position.x, p.position.y), None);
    assert_ne!(latest.paint()?, original);
    assert_eq!(before.paint()?, original);
    assert_eq!(peer.paint()?, old_peer);
    assert_eq!(
        chart::layout(a.snapshot(), graph, &mut fonts, &style, 480, 320)?.paint()?,
        original
    );
    assert!(!session.is_current(&first, &current)?);
    assert!(session.is_current(&second, &rebound)?);
    Ok(())
}

#[test]
fn selecting_a_nested_exponent_edits_only_its_subtree_and_preserves_the_inline_baseline()
-> Result<(), RenderError> {
    let (session, first, _, _, formula) = open()?;
    let second = session.attach_view(first.document(), first.layout())?;
    let original = session.bind_view(&first)?;
    let mut fonts = fonts();
    let style = TextStyle::default();
    let before = original.layout_equation(formula, &mut fonts, &style)?;
    let old_pixels = before.paint(420, 240, COLOR)?;
    assert!(old_pixels.rgba.as_chunks::<4>().0.contains(&COLOR));
    let exponent = before.bounds(PATH).unwrap();
    let path = before
        .hit_test_emu(
            exponent.left_emu + exponent.width_emu / 2,
            exponent.top_emu + exponent.height_emu / 2,
        )
        .unwrap();
    assert_eq!(path, PATH);
    assert_eq!(equation().at(&path)?, &atom("2"));
    let base = before.bounds(&[2, 1, 0, 0, 0, 0]).unwrap();
    assert!(base.baseline_emu > exponent.baseline_emu);
    assert_eq!(
        before.bounds(&[0]).unwrap().baseline_emu,
        before.baseline_emu()
    );
    assert_eq!(
        before.bounds(&[2, 1]).unwrap().baseline_emu,
        before.baseline_emu()
    );
    let doc = session.document(first.document())?;
    let changed = doc.edit(original.snapshot().version(), |tx| {
        tx.replace_equation_part(formula, &path, atom("333333"))
    })?;
    let current = session.bind_view(&second)?;
    assert_eq!(current.snapshot().version(), changed.version());
    assert!(!session.is_current(&first, &original)?);
    let Object::Equation(tree) = current.snapshot().model().object(formula)? else {
        return Err(RenderError::UnsupportedObject(formula));
    };
    assert_eq!(tree.at(&path)?, &atom("333333"));
    assert_eq!(tree.at(&[2, 1, 0, 0, 1])?, &atom("3"));
    assert_eq!(tree.at(&[2, 1, 1])?, &atom("g"));
    let after = current.layout_equation(formula, &mut fonts, &style)?;
    let new = after.bounds(PATH).unwrap();
    assert!(new.width_emu > exponent.width_emu * 5);
    let x = new.left_emu + new.width_emu * 3 / 4;
    let y = new.top_emu + new.height_emu / 2;
    assert_ne!(before.hit_test_emu(x, y).as_deref(), Some(PATH));
    assert_eq!(after.hit_test_emu(x, y).as_deref(), Some(PATH));
    assert_eq!(
        after.bounds(&[0]).unwrap().baseline_emu,
        after.baseline_emu()
    );
    assert_eq!(
        after.bounds(&[2, 1]).unwrap().baseline_emu,
        after.baseline_emu()
    );
    assert_ne!(after.paint(420, 240, COLOR)?, old_pixels);
    assert_eq!(before.paint(420, 240, COLOR)?, old_pixels);
    doc.undo(changed.version())?;
    let restored = session.bind_view(&first)?;
    assert_eq!(
        restored
            .layout_equation(formula, &mut fonts, &style)?
            .paint(420, 240, COLOR)?,
        old_pixels
    );
    assert!(!session.is_current(&second, &current)?);
    Ok(())
}

#[test]
fn equation_inherits_font_metrics_and_resource_changes_invalidate_both_views()
-> Result<(), RenderError> {
    let (mut session, first, _, _, formula) = open()?;
    let second = session.attach_view(first.document(), first.layout())?;
    let doc = session.document(first.document())?;
    let mut fonts = fonts();
    let base = TextStyle::default();
    let old = session.bind_view(&first)?;
    let unstyled = old.layout_equation(formula, &mut fonts, &base)?;
    doc.edit(old.snapshot().version(), |tx| {
        let parent = tx.insert_style(Style {
            parent: None,
            format: Format {
                font_family: Some("EOC-Latn".into()),
                font_size_hundredths_pt: NonZeroU32::new(2400),
                ..Format::default()
            },
        })?;
        let child = tx.insert_style(Style {
            parent: Some(parent),
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        })?;
        tx.set_style(formula, Some(child))
    })?;
    let a = session.bind_view(&first)?;
    let b = session.bind_view(&second)?;
    let inherited = a.layout_equation(formula, &mut fonts, &base)?;
    let mut explicit = TextStyle {
        size_emu: 24 * EMU_PER_PT,
        families: vec!["EOC-Latn".into()],
        ..base
    };
    explicit.style.weight = 700;
    let direct = math::display(&equation(), &mut fonts, &explicit)?;
    assert_eq!(direct.bounds(PATH), inherited.bounds(PATH));
    assert!(inherited.height_emu() > unstyled.height_emu() * 3 / 2);
    assert_eq!(
        direct.paint(320, 200, COLOR)?,
        inherited.paint(320, 200, COLOR)?
    );
    let generation = session.resources_changed()?;
    assert!(!session.is_current(&first, &a)? && !session.is_current(&second, &b)?);
    let active = session.bind_view(&first)?;
    assert_eq!(active.snapshot().version(), a.snapshot().version());
    assert_eq!(active.resources(), generation);
    assert_ne!(a.resources(), active.resources());
    Ok(())
}

#[test]
fn wrong_kind_and_foreign_ids_are_rejected_before_painting() -> Result<(), RenderError> {
    let (mut session, view, _, graph, formula) = open()?;
    let mut other = Model::default();
    let foreign = other.insert(Object::Equation(atom("x")))?;
    session.add_document(other, None)?;
    let bound = session.bind_view(&view)?;
    let mut fonts = Fonts::default();
    let style = TextStyle::default();
    assert_eq!(
        bound
            .layout_equation(graph, &mut fonts, &style)
            .unwrap_err(),
        RenderError::UnsupportedObject(graph)
    );
    assert_eq!(
        chart::layout(bound.snapshot(), formula, &mut fonts, &style, 300, 240).unwrap_err(),
        RenderError::UnsupportedObject(formula)
    );
    let missing = RenderError::Model(ModelError::MissingObject(foreign));
    assert_eq!(
        bound
            .layout_equation(foreign, &mut fonts, &style)
            .unwrap_err(),
        missing
    );
    assert_eq!(
        chart::layout(bound.snapshot(), foreign, &mut fonts, &style, 300, 240).unwrap_err(),
        missing
    );
    assert!(session.is_current(&view, &bound)?);
    Ok(())
}
