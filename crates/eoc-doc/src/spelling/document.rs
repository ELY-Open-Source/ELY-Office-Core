use std::collections::BTreeMap;

use eoc_model::{EditTarget, Object, Snapshot, tasks};

use super::{
    Spelling, SpellingCache, SpellingError, SpellingLanguage, SpellingRefresh, SpellingSpan,
};

impl SpellingCache {
    /// Use the caller's language only where the document has no declaration.
    pub fn refresh_document(
        &mut self,
        engine: &Spelling,
        snapshot: &Snapshot,
        undeclared: SpellingLanguage,
    ) -> Result<&SpellingRefresh, SpellingError> {
        let model = snapshot.model();
        model.check_complete()?;
        let resolve = |tag: &str, paragraph, byte| {
            SpellingLanguage::from_tag(tag).ok_or_else(|| SpellingError::UnsupportedLanguage {
                paragraph,
                byte,
                tag: tag.to_owned(),
                available: engine.available(),
            })
        };
        let default = match model.document_language() {
            Some(tag) => resolve(tag, None, 0)?,
            None => undeclared,
        };
        let mut overrides = BTreeMap::new();
        for id in model.walk_text() {
            tasks::checkpoint()?;
            if !matches!(model.object(id)?, Object::Paragraph(_)) {
                continue;
            }
            let mut spans: Vec<SpellingSpan> = Vec::new();
            for run in model.layout_formats(EditTarget::Object(id))? {
                let Some(tag) = &run.format.language else {
                    continue;
                };
                let language = resolve(tag, Some(id), run.bytes.start)?;
                if language == default {
                    continue;
                }
                if let Some(previous) = spans.last_mut()
                    && previous.language == language
                    && previous.bytes.end == run.bytes.start
                {
                    previous.bytes.end = run.bytes.end;
                } else {
                    spans.push(SpellingSpan {
                        bytes: run.bytes,
                        language,
                    });
                }
            }
            if !spans.is_empty() {
                overrides.insert(id, spans);
            }
        }
        self.refresh(engine, snapshot, default, &overrides)
    }
}
