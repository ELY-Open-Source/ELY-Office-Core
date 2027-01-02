use super::{
    Alignment, BTreeMap, BoxDesign, BoxParagraph, BoxProperties, Fill, Model, ModelError, ObjectId,
    Placeholder, ResolvedBox, TextFormat,
};

/// A text box that states everything it shows, for a file without themes, layouts and levels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandaloneBox {
    pub design: BoxDesign,
    /// Each run has the face that its script gets.
    pub formats: Vec<TextFormat>,
    pub fill: Option<Fill>,
}

fn other<T: Default + PartialEq>(value: T) -> Option<T> {
    (value != T::default()).then_some(value)
}

fn properties(found: &ResolvedBox) -> BoxProperties {
    let columns = Some(found.columns).filter(|n| *n != 1);
    BoxProperties {
        margins: found.margins.map(Some),
        columns,
        column_gap: columns.map(|_| found.column_gap),
        vertical: other(found.vertical),
        writing: other(found.writing),
        rtl_columns: other(found.rtl_columns),
        rotation: other(found.rotation),
        fit: other(found.fit),
        wrap: (!found.wrap).then_some(false),
        vertical_overflow: other(found.vertical_overflow),
        clip_horizontal: other(found.clip_horizontal),
        ..BoxProperties::default()
    }
}

impl Model {
    pub fn standalone_box(&self, id: ObjectId) -> Result<StandaloneBox, ModelError> {
        let found = self.effective_box(id)?;
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let own = self.box_design(id)?;
        let mut paragraphs = BTreeMap::<u32, BoxParagraph>::new();
        let mut formats = Vec::new();
        for (key, paragraph) in (0..).zip(&found.paragraphs) {
            let continues = own.is_some_and(|design| design.soft_breaks.contains(&key));
            if let Some(mut first) = paragraphs.last_entry().filter(|_| continues) {
                // The space below a paragraph follows its last line.
                let flow = &mut first.get_mut().flow;
                flow.after = paragraph.flow.after;
                flow.after_lines = paragraph.flow.after_lines;
                flow.after_auto = paragraph.flow.after_auto;
            } else {
                let value = BoxParagraph {
                    format: paragraph.format.clone(),
                    alignment: Some(paragraph.alignment).filter(|a| *a != Alignment::Start),
                    flow: paragraph.flow.clone(),
                    ..BoxParagraph::default()
                };
                paragraphs.insert(key, value);
            }
            let start = paragraph.bytes.start;
            formats.extend(
                paragraph
                    .formats
                    .iter()
                    .filter(|run| run.format != paragraph.format)
                    .map(|run| TextFormat {
                        bytes: start + run.bytes.start..start + run.bytes.end,
                        format: run.format.clone(),
                    }),
            );
        }
        let role = self.slide_chain(page)?.bound(own);
        Ok(StandaloneBox {
            design: BoxDesign {
                placeholder: role.map(|role| Placeholder {
                    index: None,
                    ..role
                }),
                frameless: own.is_some_and(|design| design.frameless),
                edit_prompt: own.is_some_and(|design| design.edit_prompt),
                properties: properties(&found),
                paragraphs,
                soft_breaks: own.map(|d| d.soft_breaks.clone()).unwrap_or_default(),
                ..BoxDesign::default()
            },
            formats,
            fill: found.style.fill,
        })
    }
}
