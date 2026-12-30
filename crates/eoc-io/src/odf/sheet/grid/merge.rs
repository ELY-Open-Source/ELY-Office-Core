use super::*;

// Intersect the XML runs at their boundaries. Neither dimension is expanded to individual cells.
fn align<'a, 'i: 'a, 'b, 'j: 'b>(
    mut old: impl Iterator<Item = Node<'a, 'i>>,
    mut new: impl Iterator<Item = Node<'b, 'j>>,
    spec: Axis,
    mut emit: impl FnMut(Option<Node<'a, 'i>>, Option<Node<'b, 'j>>, u32, bool) -> Result<()>,
) -> Result<()> {
    let mut original = None;
    let mut generated = None;
    let (mut a, mut b, mut start) = (0, 0, 0);
    loop {
        if start == a {
            original = old.next();
            if let Some(node) = original {
                extent(node, spec.repeat, &mut a, spec.limit)?;
            } else {
                a = u32::MAX;
            }
        }
        if start == b {
            generated = new.next();
            if let Some(node) = generated {
                extent(node, spec.repeat, &mut b, spec.limit)?;
            } else {
                b = u32::MAX;
            }
        }
        if original.is_none() && generated.is_none() {
            break;
        }
        let end = a.min(b);
        emit(original, generated, end - start, end == a)?;
        start = end;
    }
    Ok(())
}

fn copy(
    original: Option<Node<'_, '_>>,
    generated: Node<'_, '_>,
    count: u32,
    spec: Axis,
    edits: &mut Edits,
) -> Result<()> {
    let repeated = (count > 1).then(|| count.to_string());
    styles::attr(generated, TABLE, spec.repeat, repeated.as_deref(), edits)?;
    if let Some(node) = original {
        for key in ["style-name", DEFAULT, "visibility"] {
            if let Some(value) = node.attribute((TABLE, key)) {
                styles::attr(generated, TABLE, key, Some(value), edits)?;
            }
        }
    }
    Ok(())
}

fn row(
    original: Option<Node<'_, '_>>,
    generated: Node<'_, '_>,
    blank: Node<'_, '_>,
    count: u32,
) -> Result<String> {
    let mut output = Edits::default();
    copy(original, generated, count, ROW_AXIS, &mut output)?;
    let mut content = String::new();
    align(
        original.into_iter().flat_map(cells),
        cells(generated),
        COLUMN_AXIS,
        |old, new, n, _| {
            let node = new.unwrap_or(blank);
            let mut local = Edits::default();
            copy(old, node, n, COLUMN_AXIS, &mut local)?;
            append(&mut content, &local.apply_node(node)?)
        },
    )?;
    output.set_inner(generated, content)?;
    output.apply_node(generated)
}

fn outer<'a, 'i>(node: Node<'a, 'i>, sheet: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    node.ancestors()
        .take_while(|&n| n != sheet)
        .last()
        .ok_or(Error::InvalidXml)
}

pub(in crate::odf::sheet) fn replace(
    sheet: Node<'_, '_>,
    rows: &[Node<'_, '_>],
    columns: String,
    generated: String,
    edits: &mut Edits,
) -> Result<()> {
    let source = format!(r#"<rows>{generated}</rows>"#);
    let tree = parse(&source)?;
    let empty =
        format!(r#"<table:table-row xmlns:table="{TABLE}"><table:table-cell/></table:table-row>"#);
    let blanks = parse(&empty)?;
    let blank_row = blanks.root_element();
    let blank_cell = blank_row.first_element_child().ok_or(Error::InvalidXml)?;
    let mut output = String::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    align(
        rows.iter().copied(),
        tree.root_element().children().filter(Node::is_element),
        ROW_AXIS,
        |old, new, count, last| {
            let xml = row(old, new.unwrap_or(blank_row), blank_cell, count)?;
            remaining = remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
            append(&mut output, &xml)?;
            if last && let Some(node) = old {
                edits.replace(node.range(), std::mem::take(&mut output));
            }
            Ok(())
        },
    )?;
    if let (Some(&first), Some(&last)) = (rows.first(), rows.last()) {
        if !columns.is_empty() {
            let at = outer(first, sheet)?.range().start;
            edits.replace(at..at, columns);
        }
        if !output.is_empty() {
            let at = outer(last, sheet)?.range().end;
            edits.replace(at..at, output);
        }
    } else {
        let mut tail = columns;
        append(&mut tail, &output)?;
        if let Some(names) = sheet
            .children()
            .find(|n| n.has_tag_name((TABLE, "named-expressions")))
        {
            let at = names.range().start;
            edits.replace(at..at, tail);
        } else {
            edits.append(sheet, tail)?;
        }
    }
    Ok(())
}
