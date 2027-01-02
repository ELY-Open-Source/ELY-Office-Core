use std::collections::BTreeMap;

pub(crate) use eoc_model::format_number as number;
use eoc_model::{ListSuffix, Model, ModelError, Object, ObjectId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLabel {
    pub paragraph: ObjectId,
    pub text: String,
    pub counters: [Option<u32>; 9],
    pub suffix: ListSuffix,
    pub indent: i32,
    pub first_line: i32,
}

pub fn list_labels(model: &Model) -> Result<Vec<ListLabel>, ModelError> {
    let mut counts = BTreeMap::new();
    let mut budget = 256 * 1024 * 1024;
    let mut labels = Vec::new();
    for id in model.walk_text() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let (_, mut flow) = model.resolved_paragraph(id)?;
        if flow.numbering.is_some() {
            model.measure_indents(id, None, &mut flow)?;
        }
        let Some(list) = &flow.numbering else {
            continue;
        };
        let state = counts
            .entry((list.instance.clone(), list.levels.clone()))
            .or_default();
        let style = &list.levels[usize::from(list.level)];
        labels.push(ListLabel {
            paragraph: id,
            text: list.next_label(state, &mut budget)?,
            counters: *state,
            suffix: style.suffix,
            indent: flow.start.or(style.indent).unwrap_or_default(),
            first_line: flow.first_line.or(style.first_line).unwrap_or_default(),
        });
    }
    Ok(labels)
}
