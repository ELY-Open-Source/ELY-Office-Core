use super::{Arc, BTreeSet, BoxDesign, ModelError, Range, ResolvedParagraph, paragraphs};

pub(super) fn spacing(
    paragraphs: &mut [ResolvedParagraph],
    design: &BoxDesign,
) -> Result<(), ModelError> {
    for &key in &design.soft_breaks {
        let index = usize::try_from(key).map_err(|_| ModelError::InvalidLocation)?;
        if index == 0 || index >= paragraphs.len() {
            return Err(ModelError::InvalidLocation);
        }
        let preceding = &mut paragraphs[index - 1].flow;
        preceding.after = Some(0);
        preceding.after_lines = None;
        preceding.after_auto = None;
        let next = &mut paragraphs[index].flow;
        next.before = Some(0);
        next.before_lines = None;
        next.before_auto = None;
        next.first_line = Some(0);
        next.suppress_numbering = true;
        if let Some(numbering) = next.numbering.take()
            && next.start.is_none()
        {
            let level = numbering
                .levels
                .get(usize::from(numbering.level))
                .ok_or(ModelError::InvalidLocation)?;
            next.start = Some(level.indent.unwrap_or_default());
        }
        next.page_break_before = None;
        next.column_break_before = None;
    }
    Ok(())
}

fn shifted(soft: &BTreeSet<u32>, edits: &[(Range<usize>, &str)], old: &str) -> BTreeSet<u32> {
    let mut result = BTreeSet::new();
    let (mut old_count, mut new_count, mut cursor) = (0usize, 0usize, 0usize);
    let mut marks = soft.iter().copied().map(|n| n as usize).peekable();
    for (range, text) in edits {
        let unchanged = old[cursor..range.start].matches('\n').count();
        let removed = old[range.clone()].matches('\n').count();
        let added = text.matches('\n').count();
        let last = old_count + unchanged + removed;
        while let Some(mark) = marks.next_if(|n| *n <= last) {
            let relative = mark - old_count;
            if relative <= unchanged + added {
                result.insert((new_count + relative) as u32);
            }
        }
        old_count = last;
        new_count += unchanged + added;
        cursor = range.end;
    }
    result.extend(marks.map(|mark| (new_count + mark - old_count) as u32));
    result
}

pub(super) fn rebase(
    design: &mut Option<Arc<BoxDesign>>,
    edits: &[(Range<usize>, &str)],
    old: &str,
) {
    let Some(current) = design.as_mut() else {
        return;
    };
    if current.soft_breaks.is_empty() {
        paragraphs::rebase(design, edits, old);
        return;
    }
    if edits
        .iter()
        .all(|(range, text)| old[range.clone()].matches('\n').count() == text.matches('\n').count())
    {
        return;
    }
    let marks = shifted(&current.soft_breaks, edits, old);
    if !current.paragraphs.is_empty() {
        let props = Arc::make_mut(current);
        for &key in &props.soft_breaks {
            if let Some(previous) = props.paragraphs.get(&(key - 1)).cloned() {
                props.paragraphs.insert(key, previous);
            }
        }
    }
    paragraphs::rebase(design, edits, old);
    if let Some(current) = design {
        let props = Arc::make_mut(current);
        props.soft_breaks = marks;
        props
            .paragraphs
            .retain(|key, _| !props.soft_breaks.contains(key));
    }
}
