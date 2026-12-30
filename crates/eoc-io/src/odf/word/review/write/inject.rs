use super::*;

pub(super) fn marks(p: Node<'_, '_>, value: &str, marks: &[Mark], edits: &mut Edits) -> Result<()> {
    let mut points = Vec::new();
    points
        .try_reserve(marks.len().checked_mul(2).ok_or(Error::Limit)?)
        .map_err(|_| Error::Limit)?;
    for (index, mark) in marks.iter().enumerate() {
        if value.get(mark.bytes.clone()).is_none() {
            return Err(Error::Unrepresentable);
        }
        points.push((mark.bytes.start, true, index, mark.start.as_str()));
        if !mark.end.is_empty() {
            points.push((mark.bytes.end, false, usize::MAX - index, mark.end.as_str()));
        }
    }
    points.sort_by_key(|&(at, start, index, _)| (at, start, index));
    let mut points = points.into_iter().peekable();
    let mut budget = MAX_EXPANDED_BYTES;
    let decoded = text::decode(p, value.len(), |node, _, _, range| {
        let span = range.start.min(value.len())..range.end.min(value.len());
        if span.is_empty() || points.peek().is_none_or(|v| v.0 > span.end) {
            return Ok(());
        }
        let mut xml = String::new();
        let mut cursor = span.start;
        let mut changed = false;
        let declare = node
            .parent_element()
            .is_none_or(|n| n.lookup_namespace_uri(Some("text")) != Some(TEXT));
        while let Some((at, _, _, mark)) = points.next_if(|v| v.0 <= span.end) {
            if at == span.start || at == span.end {
                let pos = if at == span.start {
                    node.range().start
                } else {
                    node.range().end
                };
                edits.replace(pos..pos, mark.to_owned());
            } else {
                xml.push_str(&text::content(
                    value.get(cursor..at).ok_or(Error::Unrepresentable)?,
                    declare,
                )?);
                xml.push_str(mark);
                cursor = at;
                changed = true;
            }
        }
        if changed {
            xml.push_str(&text::content(
                value.get(cursor..span.end).ok_or(Error::Unrepresentable)?,
                declare,
            )?);
            charge(&mut budget, xml.len())?;
            edits.replace(node.range(), xml);
        }
        Ok(())
    })?;
    if decoded != value {
        return Err(Error::Unrepresentable);
    }
    if value.is_empty() {
        let mut xml = String::new();
        for (_, _, _, mark) in points {
            xml.push_str(mark);
        }
        if !xml.is_empty() {
            edits.append(p, xml)?;
        }
    } else if points.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}
