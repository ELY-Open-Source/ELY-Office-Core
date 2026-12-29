use eoc_model::{Drawing, EMU_PER_LOGICAL_PX, EMU_PER_PT, Model, Object, Shape};
use roxmltree::Node;

use super::{DRAW, OFFICE, SVG, TABLE, TEXT, text, units};
use crate::xml::Edits;
use crate::{Bounds, DocumentApp, Error, MAX_EXPANDED_BYTES, Result, textbox};

pub(super) const PRESENTATION: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
const ANIM: &str = "urn:oasis:names:tc:opendocument:xmlns:animation:1.0";
const EMU_PER_CM: i128 = 360_000;

pub(super) fn blank() -> &'static str {
    r#"<draw:page draw:name="Slide 1" draw:master-page-name="Default"/>"#
}

fn emu(raw: &str) -> Result<i128> {
    let (number, unit) = raw
        .split_at_checked(raw.len().saturating_sub(2))
        .ok_or(Error::InvalidXml)?;
    let scale = match unit {
        "cm" => EMU_PER_CM,
        "mm" => EMU_PER_CM / 10,
        "in" => i128::from(EMU_PER_PT) * 72,
        "pt" => i128::from(EMU_PER_PT),
        "pc" => i128::from(EMU_PER_PT) * 12,
        "px" => i128::from(EMU_PER_LOGICAL_PX),
        _ => return Err(Error::InvalidXml),
    };
    let magnitude = number.strip_prefix('-').unwrap_or(number);
    let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|d| d.is_ascii_digit())
    {
        return Err(Error::InvalidXml);
    }
    let units = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().map_err(|_| Error::Limit)?
    };
    // Carry tenths from right to left so an arbitrary decimal rounds only once.
    let tenths = fraction.bytes().rev().fold(0, |carry, digit| {
        carry / 10 + i128::from(digit - b'0') * scale
    });
    let length = i128::from(units) * scale + (tenths + 5) / 10;
    Ok(if number.starts_with('-') {
        -length
    } else {
        length
    })
}

fn cm(value: i128) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let scaled = (value.abs() * 1_000_000 + EMU_PER_CM / 2) / EMU_PER_CM;
    format!("{sign}{}.{:06}cm", scaled / 1_000_000, scaled % 1_000_000)
}

fn geometry(frame: Node<'_, '_>) -> Result<Bounds> {
    if frame.has_attribute((DRAW, "transform")) {
        return Err(Error::Unsupported);
    }
    let offset = |name: &str| {
        let raw = frame.attribute((SVG, name)).unwrap_or("0cm");
        i64::try_from(emu(raw)?).map_err(|_| Error::Limit)
    };
    let extent = |name: &str| {
        let raw = frame.attribute((SVG, name)).ok_or(Error::Unsupported)?;
        let value = emu(raw)?;
        if value < 0 {
            return Err(Error::InvalidXml);
        }
        u64::try_from(value).map_err(|_| Error::Limit)
    };
    Ok((
        offset("x")?,
        offset("y")?,
        extent("width")?,
        extent("height")?,
    ))
}

fn boxes<'a, 'i>(page: Node<'a, 'i>) -> impl Iterator<Item = (Node<'a, 'i>, Node<'a, 'i>)> {
    page.children()
        .filter(|n| n.has_tag_name((DRAW, "frame")))
        .filter_map(|frame| {
            frame
                .children()
                .find(|n| n.has_tag_name((DRAW, "text-box")))
                .map(|body| (frame, body))
        })
}

fn paragraph(n: Node<'_, '_>) -> bool {
    n.has_tag_name((TEXT, "p")) || n.has_tag_name((TEXT, "h"))
}

pub(super) fn read(page: Node<'_, '_>, model: &mut Model, remaining: &mut usize) -> Result<()> {
    for (frame, container) in boxes(page) {
        let (left_emu, top_emu, width_emu, height_emu) = geometry(frame)?;
        let mut value = String::new();
        *remaining = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        for (i, p) in container.children().filter(|n| paragraph(*n)).enumerate() {
            let separator = usize::from(i != 0);
            let limit = remaining.checked_sub(separator).ok_or(Error::Limit)?;
            let line = text::read(p, limit)?;
            let len = line.len() + separator;
            *remaining = limit - line.len();
            value.try_reserve(len).map_err(|_| Error::Limit)?;
            if i != 0 {
                value.push('\n');
            }
            value.push_str(&line);
        }
        model.insert(Object::Drawing(Drawing {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
            shape: Shape::TextBox(value),
        }))?;
    }
    Ok(())
}

fn insert(body: Node<'_, '_>, bounds: Bounds, value: &str, edits: &mut Edits) -> Result<()> {
    let mut pages = units(body, DocumentApp::Show);
    let page = pages.next().ok_or(Error::Unrepresentable)?;
    if pages.next().is_some()
        || page
            .children()
            .any(|n| n.tag_name().namespace() == Some(DRAW) && !n.has_tag_name((DRAW, "layer-set")))
    {
        return Err(Error::Unrepresentable);
    }
    let (x, y, width, height) = bounds;
    let frame = format!(
        r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}" draw:name="TextBox 1"
svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}"><draw:text-box>{}</draw:text-box></draw:frame>"#,
        cm(x.into()),
        cm(y.into()),
        cm(width.into()),
        cm(height.into()),
        text::paragraph(value)?,
    );
    let tail = page.children().find(|n| {
        n.tag_name().namespace() == Some(ANIM)
            || n.has_tag_name((PRESENTATION, "animations"))
            || n.has_tag_name((PRESENTATION, "notes"))
            || n.has_tag_name((OFFICE, "annotation"))
    });
    if let Some(tail) = tail {
        let start = tail.range().start;
        edits.replace(start..start, frame);
    } else {
        edits.append(page, frame)?;
    }
    Ok(())
}

fn update(
    frame: Node<'_, '_>,
    container: Node<'_, '_>,
    old: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if frame.has_attribute((DRAW, "copy-of"))
        || container.has_attribute((DRAW, "chain-next-name"))
        || matches!(
            frame.attribute((PRESENTATION, "placeholder")),
            Some("1" | "true")
        )
        || frame.children().any(|n| {
            n != container
                && (n.has_tag_name((TABLE, "table"))
                    || (n.tag_name().namespace() == Some(DRAW)
                        && matches!(
                            n.tag_name().name(),
                            "text-box"
                                | "image"
                                | "object"
                                | "object-ole"
                                | "applet"
                                | "floating-frame"
                                | "plugin"
                        )))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let mut children = container.children().filter(Node::is_element);
    match children.next() {
        Some(p)
            if paragraph(p)
                && children.next().is_none()
                && text::read(p, MAX_EXPANDED_BYTES)? == old =>
        {
            text::set(p, value, edits)
        }
        None if old.is_empty() => edits.append(container, text::paragraph(value)?),
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    if before.order().is_empty()
        && let [id] = after.order()
    {
        let (geometry, value) = textbox(after, *id)?;
        return insert(body, geometry, value, edits);
    }
    if before.order() != after.order() {
        return Err(Error::Unrepresentable);
    }
    let mut frames = units(body, DocumentApp::Show).flat_map(boxes);
    for &id in before.order() {
        let (frame, container) = frames.next().ok_or(Error::Unrepresentable)?;
        let (previous, old) = textbox(before, id)?;
        let (next, value) = textbox(after, id)?;
        if previous != next {
            return Err(Error::Unrepresentable);
        }
        if old != value {
            update(frame, container, old, value, edits)?;
        }
    }
    if frames.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    #[test]
    fn physical_units_and_signed_decimal_lengths_round_once() -> Result<()> {
        for unit in ["1in", "2.54cm", "25.4mm", "72.pt", "6pc", "96px"] {
            assert_eq!(emu(unit)?, 914400);
        }
        assert_eq!(emu("-.5in")?, -457200);
        assert_eq!(emu("-.000125mm")?, -5);
        assert_eq!(emu("-.00012499999999999999999999999999999999999mm")?, -4);
        for value in [i128::from(i64::MIN), -1, 0, 1, 2, 635, i128::from(u64::MAX)] {
            assert_eq!(emu(&cm(value))?, value);
        }
        for raw in ["", "cm", "-.pt", "1.4.5px", "1 cm", "1e2mm", "1%", "1em"] {
            assert_eq!(emu(raw), Err(Error::InvalidXml));
        }
        Ok(())
    }

    #[test]
    fn the_first_frame_precedes_animations_notes_and_annotations() -> Result<()> {
        for tail in ["", "<anim:par/>", "<p:notes/>", "<o:annotation/>"] {
            let page = if tail.is_empty() {
                blank().to_owned()
            } else {
                format!(r#"<draw:page draw:master-page-name="Default">{tail}</draw:page>"#)
            };
            let source = format!(
                r#"<o:presentation xmlns:o="{OFFICE}" xmlns:draw="{DRAW}" xmlns:svg="urn:1"
xmlns:p="{PRESENTATION}" xmlns:anim="{ANIM}" xmlns:text="urn:2">{page}</o:presentation>"#
            );
            let doc = parse(&source)?;
            let mut after = Model::default();
            let value = " 初版往返校验文本\t<&>\n ";
            let id = after.insert(Object::Drawing(Drawing {
                left_emu: -1,
                top_emu: 2,
                width_emu: 914401,
                height_emu: 381001,
                shape: Shape::TextBox(value.into()),
            }))?;
            let mut edits = Edits::default();
            write(doc.root_element(), &Model::default(), &after, &mut edits)?;
            let output = edits.apply(&source)?;
            let reopened = parse(&output)?;
            let body = reopened.root_element();
            let (frame, _) = units(body, DocumentApp::Show)
                .flat_map(boxes)
                .next()
                .unwrap();
            assert_eq!(frame.attribute((DRAW, "name")), Some("TextBox 1"));
            assert_eq!(
                frame.next_sibling_element().map(|n| &output[n.range()]),
                (!tail.is_empty()).then_some(tail)
            );
            let mut result = Model::default();
            crate::odf::read_all(body, DocumentApp::Show, &mut result)?;
            assert_eq!(result.order().len(), 1);
            assert_eq!(result.object(result.order()[0])?, after.object(id)?);
        }
        Ok(())
    }

    #[test]
    fn editing_the_second_page_preserves_geometry_styles_notes_and_extensions() -> Result<()> {
        let source = format!(
            r#"<o:presentation xmlns:o="{OFFICE}" xmlns:d="{DRAW}" xmlns:t="{TEXT}" xmlns:s="{SVG}"
xmlns:p="{PRESENTATION}" xmlns:u="urn:1">
<d:page d:master-page-name="Default">
<d:frame s:width="1cm" s:height="1mm"><d:text-box><t:p>1</t:p><t:p>2</t:p></d:text-box></d:frame>
<p:notes><d:frame s:width="2cm" s:height="1cm"><d:text-box><t:p>3</t:p></d:text-box></d:frame></p:notes>
</d:page>
<d:page d:master-page-name="Default">
<d:frame s:x="-.5in" s:y="12pt" s:width="6pc" s:height="96px" u:id="1">
<d:text-box><t:p><t:span t:style-name="s1">初版往返校验文本</t:span></t:p></d:text-box><u:data/>
</d:frame></d:page></o:presentation>"#
        );
        let xml = parse(&source)?;
        let body = xml.root_element();
        let mut model = Model::default();
        crate::odf::read_all(body, DocumentApp::Show, &mut model)?;
        assert_eq!(model.order().len(), 2);
        let id = model.order()[1];
        assert_eq!(
            textbox(&model, model.order()[0])?,
            ((0, 0, 360000, 36000), "1\n2")
        );
        assert_eq!(
            textbox(&model, id)?,
            ((-457200, 152400, 914400, 914400), "初版往返校验文本")
        );
        let doc = eoc_model::Document::new(model)?;
        let base = doc.snapshot()?;
        let next = doc.edit(base.version(), |draft| {
            let Object::Drawing(mut shape) = draft.model().object(id)?.clone() else {
                unreachable!()
            };
            shape.shape = Shape::TextBox("修订后往返校验文本".into());
            draft.replace(id, Object::Drawing(shape))
        })?;
        let mut edits = Edits::default();
        write(body, base.model(), next.model(), &mut edits)?;
        let output = edits.apply(&source)?;
        assert_eq!(
            output,
            source.replace("初版往返校验文本", "修订后往返校验文本")
        );
        let mut reopened = Model::default();
        crate::odf::read_all(
            parse(&output)?.root_element(),
            DocumentApp::Show,
            &mut reopened,
        )?;
        assert_eq!(
            reopened.object(reopened.order()[1])?,
            next.model().object(id)?
        );
        Ok(())
    }

    #[test]
    fn uncertain_geometry_or_competing_representations_are_rejected() -> Result<()> {
        for (attrs, error) in [
            (r#"s:height="1pt""#, Error::Unsupported),
            (
                r#"s:width="2pt" s:height="1pt" d:transform="rotate(1)""#,
                Error::Unsupported,
            ),
            (r#"s:width="-2pt" s:height="1pt""#, Error::InvalidXml),
        ] {
            let input = format!(r#"<d:frame xmlns:d="{DRAW}" xmlns:s="{SVG}" {attrs}/>"#);
            assert_eq!(geometry(parse(&input)?.root_element()), Err(error));
        }
        for (body, extra) in [
            ("<t:p>1</t:p><t:p>2</t:p>", ""),
            ("<t:p>1</t:p>", "<d:image/>"),
            ("<t:p>1</t:p>", "<d:text-box/>"),
        ] {
            let input = format!(
                r#"<d:frame xmlns:d="{DRAW}" xmlns:t="{TEXT}"><d:text-box>{body}</d:text-box>{extra}</d:frame>"#
            );
            let xml = parse(&input)?;
            let frame = xml.root_element();
            let container = frame.first_element_child().unwrap();
            let mut edits = Edits::default();
            assert_eq!(
                update(frame, container, "1", "2", &mut edits),
                Err(Error::Unrepresentable)
            );
            assert_eq!(edits.apply(&input)?, input);
        }
        Ok(())
    }
}
