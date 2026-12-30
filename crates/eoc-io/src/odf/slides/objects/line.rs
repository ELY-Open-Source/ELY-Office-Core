//! OpenDocument 1.3 Part 3 §§10.3.3, 10.3.7, 19.530, 19.574.
use eoc_model::{Drawing, Segment, Shape, VectorPath};
use roxmltree::Node;

use super::{
    attribute, bounds, cm, emu, geometry,
    transform::{self, Turn},
};
use crate::odf::{DRAW, SVG, TEXT};
use crate::xml::{Edits, parse};
use crate::{Bounds, Error, Result};

type Endpoints = [[i64; 2]; 2];

fn points(value: &Drawing) -> Result<Endpoints> {
    if let Shape::Path(path) = &value.shape
        && !path.even_odd
        && value.width_emu > 0
        && value.height_emu > 0
        && let [Segment::Move(start), Segment::Line(end)] = path.segments.as_slice()
        && start != end
    {
        return Ok([*start, *end]);
    }
    Err(Error::Unrepresentable)
}

fn number(input: &mut &str, first: bool) -> Result<i64> {
    let part = input.trim_ascii_start();
    let raw = if !first && part.starts_with(',') {
        part[1..].trim_ascii_start()
    } else {
        if !first && part.len() == input.len() && !part.starts_with(['+', '-']) {
            return Err(Error::Unsupported);
        }
        part
    };
    let sign = usize::from(raw.starts_with(['+', '-']));
    let size = raw[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if size == 0 {
        return Err(Error::Unsupported);
    }
    let (number, rest) = raw.split_at(size + sign);
    *input = rest;
    number.parse().map_err(|_| Error::Unsupported)
}

fn endpoints(mut data: &str) -> Result<Endpoints> {
    let implicit_relative = data.trim_ascii_start().starts_with('m');
    data = data
        .trim_ascii_start()
        .strip_prefix(['M', 'm'])
        .ok_or(Error::Unsupported)?;
    let [x, y] = [number(&mut data, true)?, number(&mut data, false)?];
    let command = data
        .trim_ascii_start()
        .chars()
        .next()
        .ok_or(Error::Unsupported)?;
    let explicit = matches!(command, 'L' | 'l' | 'V' | 'v' | 'H' | 'h');
    if explicit {
        data = &data.trim_ascii_start()[1..];
    }
    let relative = matches!(command, 'l' | 'v' | 'h') || !explicit && implicit_relative;
    let component = |v: i64, origin: i64| {
        if relative {
            v.checked_add(origin).ok_or(Error::Unsupported)
        } else {
            Ok(v)
        }
    };
    let mut end = [x, y];
    if !matches!(command, 'V' | 'v') {
        end[0] = component(number(&mut data, explicit)?, x)?;
    }
    if !matches!(command, 'H' | 'h') {
        end[1] = component(number(&mut data, matches!(command, 'V' | 'v'))?, y)?;
    }
    if !data.trim_ascii().is_empty() || end == [x, y] {
        return Err(Error::Unsupported);
    }
    Ok([[x, y], end])
}

fn path(frame: Node<'_, '_>, w: u64, h: u64) -> Result<Endpoints> {
    let mut values = frame
        .attribute((SVG, "viewBox"))
        .ok_or(Error::Unsupported)?
        .split_ascii_whitespace();
    let mut next = || {
        values
            .next()
            .ok_or(Error::Unsupported)?
            .parse::<i64>()
            .map_err(|_| Error::Unsupported)
    };
    let [x, y, width, height] = [next()?, next()?, next()?, next()?];
    if values.next().is_some() || width <= 0 || height <= 0 || w == 0 || h == 0 {
        return Err(Error::Unsupported);
    }
    let mut points = endpoints(frame.attribute((SVG, "d")).ok_or(Error::Unsupported)?)?;
    let scale = |value: i64, base: i64, size: i64, length: u64| {
        let v = (i128::from(value) - i128::from(base))
            .checked_mul(i128::from(length))
            .ok_or(Error::Limit)?;
        let d = i128::from(size);
        let rounded = v.checked_add(v.signum() * (d / 2)).ok_or(Error::Limit)?;
        i64::try_from(rounded / d).map_err(|_| Error::Unsupported)
    };
    for p in &mut points {
        *p = [scale(p[0], x, width, w)?, scale(p[1], y, height, h)?];
    }
    Ok(points)
}

fn segment(frame: Node<'_, '_>) -> Result<(Bounds, Endpoints)> {
    let coord = |name| {
        let raw = frame.attribute((SVG, name)).ok_or(Error::Unsupported)?;
        i64::try_from(emu(raw)?).map_err(|_| Error::Limit)
    };
    let [x, y, u, v] = [coord("x1")?, coord("y1")?, coord("x2")?, coord("y2")?];
    let (left, top) = (x.min(u), y.min(v));
    let (w, h) = (x.abs_diff(u).max(1), y.abs_diff(v).max(1));
    let pos = transform::read(frame, (left, top, w, h))?.0;
    let point = |x: i64, y: i64| -> Result<[i64; 2]> {
        Ok([
            x.checked_sub(left).ok_or(Error::Limit)?,
            y.checked_sub(top).ok_or(Error::Limit)?,
        ])
    };
    Ok((pos, [point(x, y)?, point(u, v)?]))
}

pub(super) fn read(frame: Node<'_, '_>) -> Result<Drawing> {
    if frame
        .children()
        .any(|n| n.tag_name().namespace() == Some(TEXT))
    {
        return Err(Error::Unsupported);
    }
    let (position, [a, b]) = if frame.has_tag_name((DRAW, "line")) {
        segment(frame)?
    } else if frame.has_tag_name((DRAW, "path")) {
        let bounds = geometry(frame)?;
        (bounds, path(frame, bounds.2, bounds.3)?)
    } else {
        return Err(Error::Unsupported);
    };
    if a == b {
        return Err(Error::Unsupported);
    }
    let (left_emu, top_emu, width_emu, height_emu) = position;
    Ok(Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape: Shape::Path(VectorPath {
            even_odd: false,
            segments: vec![Segment::Move(a), Segment::Line(b)],
        }),
    })
}

pub(super) fn pad(
    frame: Node<'_, '_>,
    drawing: &mut Drawing,
    stroke: Option<eoc_model::Stroke>,
) -> Result<()> {
    if !frame.has_tag_name((DRAW, "line")) || frame.has_attribute((DRAW, "transform")) {
        return Ok(());
    }
    let Some(stroke) = stroke.filter(|s| s.width_emu > 1) else {
        return Ok(());
    };
    let half = i64::try_from(stroke.width_emu / 2).map_err(|_| Error::Limit)?;
    let Shape::Path(path) = &mut drawing.shape else {
        return Err(Error::Unsupported);
    };
    let [Segment::Move(start), Segment::Line(end)] = path.segments.as_mut_slice() else {
        return Err(Error::Unsupported);
    };
    for (axis, origin, extent) in [
        (0, &mut drawing.left_emu, &mut drawing.width_emu),
        (1, &mut drawing.top_emu, &mut drawing.height_emu),
    ] {
        if *extent == 1 && start[axis] == end[axis] && start[axis] == 0 {
            *origin = origin.checked_sub(half).ok_or(Error::Limit)?;
            *extent = stroke.width_emu;
            start[axis] = half;
            end[axis] = half;
        }
    }
    Ok(())
}

fn data([[x, y], [u, v]]: Endpoints) -> String {
    format!("M{x} {y} L{u} {v}")
}

pub(super) fn write(value: &Drawing, turn: Turn, z: Option<u64>) -> Result<String> {
    let line = data(points(value)?);
    let pos = bounds(value);
    let (x, y, w, h) = pos;
    let order = z
        .map(|n| format!(r#" draw:z-index="{n}""#))
        .unwrap_or_default();
    let source = format!(
        r#"<draw:path xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{order} svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}" svg:viewBox="0 0 {w} {h}" svg:d="{line}"/>"#,
        cm(x.into()),
        cm(y.into()),
        cm(w.into()),
        cm(h.into())
    );
    if turn == Turn::default() {
        return Ok(source);
    }
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    transform::patch(doc.root_element(), pos, turn, &mut edits)?;
    edits.apply(&source)
}

fn retag(frame: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    let range = frame.range();
    let xml = &frame.document().input_text()[range.clone()];
    let end = xml
        .find([' ', '\t', '\r', '\n', '/', '>'])
        .ok_or(Error::InvalidXml)?;
    if !xml[..end].ends_with("line") {
        return Err(Error::InvalidXml);
    }
    edits.replace(range.start + end - 4..range.start + end, "path".to_owned());
    if !xml.ends_with("/>") {
        let last = xml.rfind("</").ok_or(Error::InvalidXml)? + 1 + end;
        if !xml.get(..last).is_some_and(|s| s.ends_with("line")) {
            return Err(Error::InvalidXml);
        }
        edits.replace(
            range.start + last - 4..range.start + last,
            "path".to_owned(),
        );
    }
    Ok(())
}

pub(super) fn patch(
    frame: Node<'_, '_>,
    drawing: &Drawing,
    turn: Turn,
    stroke: Option<eoc_model::Stroke>,
    edits: &mut Edits,
) -> Result<()> {
    let mut old = read(frame).map_err(|e| {
        if matches!(e, Error::Unsupported) {
            Error::Unrepresentable
        } else {
            e
        }
    })?;
    pad(frame, &mut old, stroke)?;
    let pos = bounds(drawing);
    let points = points(drawing)?;
    if &old == drawing && transform::read(frame, (0, 0, pos.2, pos.3))?.1 == turn {
        return Ok(());
    }
    if frame.has_tag_name((DRAW, "line")) {
        let source = write(drawing, turn, None)?;
        let doc = parse(&source)?;
        let node = doc.root_element();
        retag(frame, edits)?;
        for key in ["x1", "y1", "x2", "y2"] {
            let attr = frame
                .attribute_node((SVG, key))
                .ok_or(Error::Unrepresentable)?;
            edits.replace(attr.range(), String::new());
        }
        for (ns, key) in [
            (SVG, "x"),
            (SVG, "y"),
            (SVG, "width"),
            (SVG, "height"),
            (SVG, "viewBox"),
            (SVG, "d"),
            (DRAW, "transform"),
        ] {
            if let Some(raw) = node.attribute((ns, key)) {
                attribute(frame, ns, key, raw, edits)?;
            } else if let Some(attr) = frame.attribute_node((ns, key)) {
                edits.replace(attr.range(), String::new());
            }
        }
    } else {
        transform::patch(frame, pos, turn, edits)?;
        if path(frame, pos.2, pos.3)? != points {
            attribute(
                frame,
                SVG,
                "viewBox",
                &format!("0 0 {} {}", pos.2, pos.3),
                edits,
            )?;
            attribute(frame, SVG, "d", &data(points), edits)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        FileFormat, OdfVersion, Package, Parts,
        odf::{CONTENT, OFFICE},
    };
    use eoc_model::{DrawingStyle, Object, Stroke};

    fn sample() -> Drawing {
        Drawing {
            left_emu: 360_000,
            top_emu: 720_000,
            width_emu: 1_080_000,
            height_emu: 9_525,
            shape: Shape::Path(VectorPath {
                even_odd: false,
                segments: vec![Segment::Move([1_080_000, 4762]), Segment::Line([0, 4762])],
            }),
        }
    }

    #[test]
    fn odp_reverse_centerline_keeps_style_flip_turn_and_endpoint_edits() -> Result<()> {
        for profile in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let (pkg, doc) = Package::create(FileFormat::Odp(profile))?;
            let start = doc.snapshot()?;
            let page = start.model().slides()[0];
            let style = DrawingStyle {
                angle: 90 * 60_000,
                flip_x: true,
                stroke: Some(Stroke {
                    width_emu: 9525,
                    rgba: [1, 2, 3, 255],
                }),
                ..Default::default()
            };
            let created = doc.edit(start.version(), |tx| {
                let id = tx.insert_on_slide(page, sample())?;
                tx.set_drawing_style(id, style.clone())
            })?;
            let bytes = pkg.encode(&created)?;
            let parts = Parts::read(&bytes)?;
            assert!(
                parts
                    .text(CONTENT)?
                    .contains(r#"svg:d="M1080000 4762 L0 4762""#)
            );
            let (copy, reopened) = Package::open(&bytes)?;
            let original = reopened.snapshot()?;
            let id = original.model().order()[0];
            assert_eq!(original.model().object(id)?, &Object::Drawing(sample()));
            assert_eq!(original.model().drawing_style(id)?, Some(&style));
            let mut next = sample();
            next.left_emu = -12_700;
            next.height_emu = 360_000;
            next.shape = Shape::Path(VectorPath {
                even_odd: false,
                segments: vec![Segment::Move([0, 360_000]), Segment::Line([1_080_000, 0])],
            });
            let changed = reopened.edit(original.version(), |tx| {
                tx.replace(id, Object::Drawing(next.clone()))
            })?;
            let (_, loaded) = Package::open(&copy.encode(&changed)?)?;
            let snapshot = loaded.snapshot()?;
            let id = snapshot.model().order()[0];
            assert_eq!(snapshot.model().object(id)?, &Object::Drawing(next));
            assert_eq!(snapshot.model().drawing_style(id)?, Some(&style));
        }
        Ok(())
    }

    #[test]
    fn original_line_uses_stroke_midpoint_and_keeps_name_style_title_and_local_prefixes()
    -> Result<()> {
        let xml = format!(
            r#"<o:presentation xmlns:o="{OFFICE}" xmlns:d="{DRAW}" xmlns:s="{SVG}">
 <d:line d:style-name="L" d:name="21" s:x1="1cm" s:y1="4cm" s:x2="1cm" s:y2="2cm"><s:title>123</s:title></d:line>
</o:presentation>"#
        );
        let doc = parse(&xml)?;
        let frame = doc.root_element().first_element_child().unwrap();
        let mut shape = read(frame)?;
        pad(
            frame,
            &mut shape,
            Some(Stroke {
                width_emu: 9_525,
                rgba: [9, 8, 7, 255],
            }),
        )?;
        assert_eq!(bounds(&shape), (355_238, 720_000, 9525, 720_000));
        assert_eq!(points(&shape)?, [[4762, 720_000], [4762, 0]]);
        shape.top_emu = 127_000;
        let mut edits = Edits::default();
        patch(frame, &shape, Turn::default(), None, &mut edits)?;
        let out = edits.apply(&xml)?;
        assert!(out.contains("<d:path "));
        assert!(out.contains(r#"d:style-name="L" d:name="21""#));
        assert!(out.contains("<s:title>123</s:title></d:path>"));
        let parsed = parse(&out)?;
        assert_eq!(
            read(parsed.root_element().first_element_child().unwrap())?,
            shape
        );
        Ok(())
    }

    #[test]
    fn local_viewbox_relative_endpoint_and_rejection_of_curves_and_extra_edges() -> Result<()> {
        let xml = format!(
            r#"<d:path xmlns:d="{DRAW}" xmlns:s="{SVG}" s:x="0cm" s:y="0cm"
 s:width="2cm" s:height="3cm" s:viewBox="-10 20 100 300" s:d="m90,20 -100,300"/>"#
        );
        let doc = parse(&xml)?;
        let frame = doc.root_element();
        let value = read(frame)?;
        assert_eq!(points(&value)?, [[720_000, 0], [0, 1_080_000]]);
        assert_eq!(endpoints("m120,-15h-100")?, [[120, -15], [20, -15]]);
        assert_eq!(endpoints("M12 1 V-345")?, [[12, 1], [12, -345]]);
        let mut edits = Edits::default();
        patch(frame, &value, Turn::default(), None, &mut edits)?;
        assert_eq!(edits.apply(&xml)?, xml);
        for data in [
            "M0,0 Q1,2 3,4",
            "M0,0 L1,2 L3,4",
            "M0 0 L1 2 Z",
            "M0,0 L0,0",
        ] {
            let source = xml.replace("m90,20 -100,300", data);
            let doc = parse(&source)?;
            assert!(matches!(read(doc.root_element()), Err(Error::Unsupported)));
            assert!(matches!(
                patch(
                    doc.root_element(),
                    &value,
                    Turn::default(),
                    None,
                    &mut Edits::default()
                ),
                Err(Error::Unrepresentable)
            ));
        }
        let mut polyline = sample();
        if let Shape::Path(path) = &mut polyline.shape {
            path.segments.push(Segment::Line([0, 0]));
        }
        assert!(matches!(
            write(&polyline, Turn::default(), Some(8)),
            Err(Error::Unrepresentable)
        ));
        Ok(())
    }
}
