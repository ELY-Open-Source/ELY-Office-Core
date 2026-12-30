use super::{
    Alignment, Arc, BTreeMap, BoxDesign, BoxParagraph, BoxProperties, BoxThemeRun, Format,
    ModelError, ParagraphFlow, Range, ResolvedParagraph, TextFormat, Theme,
};
use crate::formatting::append;

fn runs(
    base: &Format,
    mut direct: &[TextFormat],
    mut symbolic: &[BoxThemeRun],
    theme: Option<&Theme>,
    bytes: Range<usize>,
) -> Result<Vec<TextFormat>, ModelError> {
    let mut result = Vec::new();
    let mut cursor = bytes.start;
    while cursor < bytes.end {
        let mut value = base.clone();
        let mut end = bytes.end;
        if let Some(run) = symbolic.first() {
            if cursor < run.bytes.start {
                end = end.min(run.bytes.start);
            } else {
                if let Some(slot) = run.font {
                    let face = theme.ok_or(ModelError::InvalidLocation)?.font(slot);
                    if !face.is_empty() {
                        value.font_family = Some(face.to_owned());
                    }
                }
                if let Some(slot) = run.color {
                    value.color_rgb = Some(super::inheritance::color(theme, slot)?);
                }
                end = end.min(run.bytes.end);
            }
        }
        if let Some(run) = direct.first() {
            if cursor < run.bytes.start {
                end = end.min(run.bytes.start);
            } else {
                value.overlay(&run.format);
                end = end.min(run.bytes.end);
            }
        }
        append(&mut result, cursor - bytes.start..end - bytes.start, &value);
        if direct.first().is_some_and(|r| r.bytes.end == end) {
            direct = &direct[1..];
        }
        if symbolic.first().is_some_and(|r| r.bytes.end == end) {
            symbolic = &symbolic[1..];
        }
        cursor = end;
    }
    Ok(result)
}

impl BoxParagraph {
    fn depth(&self) -> Option<u8> {
        self.level
            .or_else(|| self.flow.numbering.as_ref().map(|n| n.level))
    }

    fn apply(
        &self,
        result: &mut ResolvedParagraph,
        theme: Option<&Theme>,
    ) -> Result<(), ModelError> {
        result.format.overlay(&self.format);
        if let Some(slot) = self.theme_font {
            let theme = theme.ok_or(ModelError::InvalidLocation)?;
            let face = theme.font(slot);
            if !face.is_empty() {
                result.format.font_family = Some(face.to_owned());
            }
        }
        if let Some(slot) = self.theme_color {
            result.format.color_rgb = Some(super::inheritance::color(theme, slot)?);
        }
        result.alignment = self.alignment.unwrap_or(result.alignment);
        let mut flow = self.flow.clone();
        flow.inherit(&result.flow);
        result.flow = flow;
        Ok(())
    }
}

pub(super) fn resolve(
    text: &str,
    mut direct: &[TextFormat],
    layers: &[&BoxProperties],
    design: Option<&BoxDesign>,
    theme: Option<&Theme>,
    base: &Format,
    object: Option<&Format>,
) -> Result<Vec<ResolvedParagraph>, ModelError> {
    let depth = layers
        .iter()
        .rev()
        .find_map(|p| p.paragraph.depth())
        .unwrap_or(0);
    let mut symbolic = design.map_or(&[][..], |d| d.theme_runs.as_slice());
    let mut start = 0;
    let mut paragraphs = Vec::new();
    for (index, paragraph) in text.split('\n').enumerate() {
        let key = u32::try_from(index).map_err(|_| ModelError::ResourceLimit)?;
        let local = design.and_then(|d| d.paragraphs.get(&key));
        let level = local.and_then(BoxParagraph::depth).unwrap_or(depth);
        let end = start + paragraph.len();
        let mut resolved = ResolvedParagraph {
            bytes: start..end,
            format: base.clone(),
            formats: Vec::new(),
            alignment: Alignment::Start,
            flow: ParagraphFlow::default(),
            level,
        };
        for layer in layers {
            layer.paragraph.apply(&mut resolved, theme)?;
            if let Some(p) = layer.levels.get(&level) {
                p.apply(&mut resolved, theme)?;
            }
        }
        if let Some(format) = object {
            resolved.format.overlay(format);
        }
        if let Some(p) = local {
            p.apply(&mut resolved, theme)?;
        }
        if let Some(numbering) = &mut resolved.flow.numbering
            && usize::from(level) < numbering.levels.len()
        {
            numbering.level = level;
        }
        while direct.first().is_some_and(|run| run.bytes.end <= start) {
            direct = &direct[1..];
        }
        while symbolic.first().is_some_and(|run| run.bytes.end <= start) {
            symbolic = &symbolic[1..];
        }
        resolved.formats = runs(&resolved.format, direct, symbolic, theme, start..end)?;
        paragraphs.push(resolved);
        start = end + 1;
    }
    Ok(paragraphs)
}

struct Rebase<'a> {
    source: &'a BTreeMap<u32, BoxParagraph>,
    result: BTreeMap<u32, BoxParagraph>,
    old: u32,
    new: u32,
    current: Option<BoxParagraph>,
    empty: bool,
}

impl Rebase<'_> {
    fn emit(&mut self) {
        if let Some(value) = self.current.take() {
            self.result.insert(self.new, value);
        }
        self.new += 1;
        self.empty = true;
    }

    fn consume(&mut self, text: &str) {
        for _ in text.matches('\n') {
            self.emit();
            self.old += 1;
            self.current = self.source.get(&self.old).cloned();
        }
        if !text.is_empty() {
            self.empty = text.ends_with('\n');
        }
    }

    fn replace(&mut self, removed: &str, replacement: &str) {
        let mut breaks = removed.matches('\n').count();
        for _ in replacement.matches('\n') {
            if breaks > 0 {
                self.emit();
                breaks -= 1;
                self.old += 1;
                self.current = self.source.get(&self.old).cloned();
            } else {
                let mut next = self.current.clone();
                if let Some(p) = &mut next {
                    if let Some(list) = &mut p.flow.numbering {
                        list.restart = None;
                    }
                    p.flow.column_break_before = None;
                    p.flow.page_break_before = None;
                }
                self.emit();
                self.current = next;
            }
        }
        if !replacement.is_empty() {
            self.empty = replacement.ends_with('\n');
        }
        if breaks > 0 {
            self.old += breaks as u32;
            if self.empty {
                self.current = self.source.get(&self.old).cloned();
            }
        }
    }
}

pub(super) fn rebase(
    design: &mut Option<Arc<BoxDesign>>,
    edits: &[(Range<usize>, &str)],
    old: &str,
) {
    let Some(design) = design else { return };
    if design.paragraphs.is_empty()
        || edits.iter().all(|(range, inserted)| {
            old[range.clone()].matches('\n').count() == inserted.matches('\n').count()
        })
    {
        return;
    }
    let mut map = Rebase {
        source: &design.paragraphs,
        result: BTreeMap::new(),
        old: 0,
        new: 0,
        current: design.paragraphs.get(&0).cloned(),
        empty: true,
    };
    let mut cursor = 0;
    for (range, inserted) in edits {
        map.consume(&old[cursor..range.start]);
        map.replace(&old[range.clone()], inserted);
        cursor = range.end;
    }
    map.consume(&old[cursor..]);
    map.emit();
    let result = map.result;
    Arc::make_mut(design).paragraphs = result;
}
