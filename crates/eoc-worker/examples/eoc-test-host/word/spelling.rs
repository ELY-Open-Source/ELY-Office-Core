use super::*;
use eoc::EditTarget;
use eoc::doc::{
    Spelling, SpellingCache, SpellingError, SpellingLanguage, SpellingReport, SpellingSpan,
};
use eoc::model::Model;
use std::collections::{BTreeMap, BTreeSet};

const STAGE: &str = "word_spelling";

impl From<SpellingError> for Failure {
    fn from(error: SpellingError) -> Self {
        Self {
            stage: STAGE,
            code: format!("{error:?}"),
        }
    }
}

fn language(value: &Value) -> Result<SpellingLanguage, Failure> {
    SpellingLanguage::from_tag(text(value)?).ok_or_else(invalid)
}

fn tags(languages: &[SpellingLanguage]) -> Value {
    json!(languages.iter().map(|l| l.tag()).collect::<Vec<_>>())
}

fn ranges(report: &SpellingReport) -> Value {
    json!(
        report
            .issues
            .iter()
            .map(|i| [i.bytes.start, i.bytes.end])
            .collect::<Vec<_>>()
    )
}

fn regions(case: &Case, installed: &[SpellingLanguage]) -> Outcome {
    let groups = case.input["regions"].as_object().ok_or_else(invalid)?;
    check(
        installed.len() == 5
            && groups.len() == installed.len()
            && tags(installed) == case.observe["available"],
        STAGE,
        "available",
    )?;
    let mut seen = BTreeSet::new();
    for &expected in installed {
        let values = groups
            .get(expected.tag())
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        for value in values {
            let tag = text(value)?;
            check(
                seen.insert(tag.to_ascii_lowercase())
                    && SpellingLanguage::from_tag(tag) == Some(expected)
                    && SpellingLanguage::from_tag(&tag.to_ascii_uppercase()) == Some(expected),
                STAGE,
                "region",
            )?;
        }
        check(
            seen.contains(&expected.tag().to_ascii_lowercase()),
            STAGE,
            "region",
        )?;
    }
    check(
        seen.len() == 18 && case.observe["regions"] == seen.len(),
        STAGE,
        "regions",
    )
}

fn missing(case: &Case, snapshot: &Snapshot, id: ObjectId, span: &SpellingSpan) -> Outcome {
    let default = language(&case.input["default"])?;
    let mut partial = Spelling::default();
    let spans = std::slice::from_ref(span);
    let empty = partial.check(snapshot, id, default, spans)?;
    check(
        empty.available.is_empty()
            && empty.missing == [default, span.language]
            && empty.issues.is_empty(),
        STAGE,
        "empty",
    )?;
    let first = text(&case.before["variants"])?
        .split_whitespace()
        .next()
        .ok_or_else(invalid)?;
    partial.load(default, first)?;
    let report = partial.check(snapshot, id, default, spans)?;
    check(
        report.issues.is_empty()
            && report.missing == [span.language]
            && tags(&report.missing) == case.observe["missing"]
            && tags(&report.available) == case.observe["partial"]
            && report.available == partial.available(),
        STAGE,
        "missing",
    )
}

fn variants(case: &Case, engine: &Spelling, snapshot: &Snapshot, id: ObjectId) -> Outcome {
    let mut rejected = BTreeMap::new();
    for &lang in &engine.available() {
        let report = engine.check(snapshot, id, lang, &[])?;
        check(
            report.missing.is_empty()
                && tags(&report.available) == case.observe["available"]
                && report
                    .issues
                    .iter()
                    .all(|item| item.language == lang && item.paragraph == id),
            STAGE,
            "language",
        )?;
        rejected.insert(
            lang.tag(),
            report
                .issues
                .into_iter()
                .map(|i| i.word)
                .collect::<Vec<_>>(),
        );
    }
    check(
        json!(rejected) == case.observe["rejected"],
        STAGE,
        "variants",
    )
}

fn proof(
    case: &Case,
    engine: &mut Spelling,
    snapshot: &Snapshot,
    peer: &Snapshot,
    language: SpellingLanguage,
    other: SpellingLanguage,
) -> Outcome {
    let &[_, correct, id] = snapshot.model().order() else {
        return Err(invalid());
    };
    let &[foreign] = peer.model().order() else {
        return Err(invalid());
    };
    let user = text(&case.input["user"])?;
    let expected = text(&case.observe["suggestion"])?;
    let limit = number(&case.input["limit"])? as usize;
    let errors = text(&case.before["errors"])?;
    let report = |engine: &Spelling| engine.check(snapshot, id, language, &[]);
    let clean = engine.check(snapshot, correct, language, &[])?;
    let original = report(engine)?;
    let [first, second] = original.issues.as_slice() else {
        return Err(Failure::assertion(STAGE, "issues"));
    };
    check(
        clean.issues.is_empty()
            && clean.missing.is_empty()
            && original.missing.is_empty()
            && ranges(&original) == case.observe["issues"]
            && original.issues.iter().all(|item| {
                item.version == snapshot.version()
                    && item.paragraph == id
                    && item.language == language
                    && item.word == user
                    && errors.get(item.bytes.clone()) == Some(user)
            }),
        STAGE,
        "issues",
    )?;
    let suggestions = engine.suggest(first, limit);
    check(
        suggestions.len() <= limit && suggestions.iter().any(|s| s == expected),
        STAGE,
        "suggestion",
    )?;
    engine.ignore_once(first);
    let once = report(engine)?;
    check(
        once.issues.as_slice() == std::slice::from_ref(second)
            && ranges(&once) == case.observe["once"],
        STAGE,
        "once",
    )?;
    engine.clear_ignored();
    check(report(engine)? == original, STAGE, "clear")?;
    engine.ignore_all(second);
    let all = report(engine)?;
    check(
        all.issues.is_empty()
            && ranges(&all) == case.observe["all"]
            && ranges(&engine.check(peer, foreign, language, &[])?) == case.observe["issues"]
            && ranges(&engine.check(snapshot, id, other, &[])?) == case.observe["issues"],
        STAGE,
        "all",
    )?;
    engine.clear_ignored();
    check(
        report(engine)? == original
            && engine.add_user_word(language, user)?
            && !engine.add_user_word(language, user)?
            && report(engine)?.issues.is_empty()
            && engine
                .check(peer, foreign, language, &[])?
                .issues
                .is_empty()
            && ranges(&engine.check(snapshot, id, other, &[])?) == case.observe["issues"],
        STAGE,
        "user",
    )?;
    check(
        engine.add_user_word(language, text(&case.failure["input"])?)
            == Err(SpellingError::InvalidEntry { line: 1 })
            && json!(engine.user_words(language).collect::<Vec<_>>()) == case.observe["user_words"]
            && report(engine)?.issues.is_empty()
            && engine.remove_user_word(language, user)
            && engine.user_words(language).next().is_none()
            && report(engine)? == original,
        STAGE,
        "InvalidEntry",
    )
}

fn refresh(
    case: &Case,
    session: &Session<'_>,
    snapshot: &Snapshot,
    engine: &Spelling,
    span: SpellingSpan,
) -> Outcome {
    let doc = session.document(snapshot.version().document)?;
    let ids = snapshot.model().order();
    let variant = ids[0];
    let errors = ids[2];
    let default = language(&case.input["default"])?;
    let mut cache = SpellingCache::default();
    let mut spans = BTreeMap::new();
    let mut counts = Vec::new();
    let first = cache.refresh(engine, snapshot, default, &spans)?;
    counts.push(first.rechecked.len());
    check(
        first.version == snapshot.version()
            && first.rechecked == ids
            && first
                .report
                .issues
                .iter()
                .any(|item| item.paragraph == variant),
        STAGE,
        "initial",
    )?;
    spans.insert(variant, vec![span]);
    let switched = cache.refresh(engine, snapshot, default, &spans)?;
    counts.push(switched.rechecked.len());
    let remaining = engine.check(snapshot, errors, default, &[])?;
    check(
        switched.rechecked == [variant] && switched.report == remaining,
        STAGE,
        "span",
    )?;
    let same = cache.refresh(engine, snapshot, default, &spans)?;
    counts.push(same.rechecked.len());
    check(
        same.rechecked.is_empty() && same.report == remaining,
        STAGE,
        "stable",
    )?;
    let item = remaining.issues.first().ok_or_else(invalid)?;
    let expected = text(&case.observe["suggestion"])?;
    let replacement = engine
        .suggest(item, number(&case.input["limit"])? as usize)
        .into_iter()
        .find(|word| word == expected)
        .ok_or_else(|| Failure::assertion(STAGE, "suggestion"))?;
    let edited = doc.edit(item.version, |tx| {
        tx.replace_utf8(
            EditTarget::Object(item.paragraph),
            &[(item.bytes.clone(), &replacement)],
        )
    })?;
    let applied = cache.refresh(engine, &edited, default, &spans)?;
    counts.push(applied.rechecked.len());
    check(
        applied.version == edited.version()
            && applied.rechecked == [errors]
            && applied.report == engine.check(&edited, errors, default, &[])?
            && ranges(&applied.report) == case.observe["once"],
        STAGE,
        "apply",
    )?;
    let undo = doc.undo(edited.version())?;
    let restored = cache.refresh(engine, &undo, default, &spans)?;
    counts.push(restored.rechecked.len());
    check(
        restored.version == undo.version()
            && restored.rechecked == [errors]
            && restored.report == engine.check(&undo, errors, default, &[])?
            && ranges(&restored.report) == case.observe["issues"]
            && undo.content_id() == snapshot.content_id()
            && !doc.is_modified()?
            && json!(counts) == case.observe["rechecked"],
        STAGE,
        "rechecked",
    )
}

pub(crate) fn run(case: &Case) -> Outcome {
    let (tag, start, end): (String, usize, usize) =
        serde_json::from_value(case.input["span"].clone()).map_err(|_| invalid())?;
    let span = SpellingSpan {
        bytes: start..end,
        language: SpellingLanguage::from_tag(&tag).ok_or_else(invalid)?,
    };
    if case.failure["reject"] != "InvalidEntry"
        || case.failure["keep"] != "user_words_snapshot_history"
    {
        return Err(invalid());
    }
    let mut session = Session::default();
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text(&case.before["variants"])?.into()))?;
    model.insert(Object::Paragraph(text(&case.before["correct"])?.into()))?;
    let errors = Object::Paragraph(text(&case.before["errors"])?.into());
    model.insert(errors.clone())?;
    let key = session.add_document(model, None)?;
    let mut peer = Model::default();
    peer.insert(errors)?;
    let other = session.add_document(peer, None)?;
    let doc = session.document(key)?;
    let snapshot = doc.snapshot()?;
    let peer = session.document(other)?.snapshot()?;
    let saved = doc.saved_revision()?;
    let mut engine = Spelling::bundled()?;
    let installed = engine.available();
    regions(case, &installed)?;
    missing(case, &snapshot, id, &span)?;
    variants(case, &engine, &snapshot, id)?;
    for (i, &lang) in installed.iter().enumerate() {
        proof(
            case,
            &mut engine,
            &snapshot,
            &peer,
            lang,
            installed[(i + 1) % installed.len()],
        )?;
    }
    let version = snapshot.version();
    check(
        doc.checked_snapshot(version)?.content_id() == snapshot.content_id()
            && doc.saved_revision()? == saved
            && !doc.is_modified()?
            && !doc.can_undo(version)?
            && !doc.can_redo(version)?
            && session
                .document(other)?
                .checked_snapshot(peer.version())?
                .content_id()
                == peer.content_id(),
        STAGE,
        "snapshot_and_history",
    )?;
    refresh(case, &session, &snapshot, &engine, span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn the_recording_exercises_each_dictionary_and_rejects_a_swapped_region() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let case = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_spelling")
            .ok_or_else(invalid)?;
        run(case)?;
        let installed = [
            SpellingLanguage::EnUs,
            SpellingLanguage::EnGb,
            SpellingLanguage::EnCa,
            SpellingLanguage::EnAu,
            SpellingLanguage::EnZa,
        ];
        case.input["regions"]["en-US"][2] = json!("en-NZ");
        assert_eq!(regions(case, &installed).unwrap_err().code, "region");
        Ok(())
    }
}
