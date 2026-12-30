use super::*;
use eoc::doc::SpellingLanguage::{EnAu, EnCa, EnUs, EnZa};
use eoc::doc::{Spelling, SpellingCache, SpellingLanguage};
use eoc::model::{EditTarget, Format};
use std::ops::Range;

fn language(tag: &str) -> Format {
    Format {
        language: Some(tag.into()),
        ..Format::default()
    }
}

fn check(
    cache: &mut SpellingCache,
    engine: &Spelling,
    snapshot: &Snapshot,
    undeclared: SpellingLanguage,
    rechecked: &[ObjectId],
    expected: &[(usize, Range<usize>, SpellingLanguage)],
) -> Result<()> {
    let result = cache
        .refresh_document(engine, snapshot, undeclared)
        .unwrap();
    assert_eq!(result.version, snapshot.version());
    assert_eq!(result.rechecked, rechecked);
    assert!(result.report.missing.is_empty());
    assert_eq!(result.report.issues.len(), expected.len());
    for (issue, (index, bytes, language)) in result.report.issues.iter().zip(expected) {
        let paragraph = snapshot.model().order()[*index];
        let text = EditTarget::Object(paragraph).text(snapshot.model())?;
        assert_eq!(issue.version, snapshot.version());
        assert_eq!(issue.paragraph, paragraph);
        assert_eq!(&issue.bytes, bytes);
        assert_eq!(issue.word, &text[bytes.clone()]);
        assert_eq!(issue.language, *language);
    }
    Ok(())
}

#[test]
fn mixed_languages_follow_word_ranges_through_history_and_reopen() -> Result<()> {
    let engine = Spelling::bundled().unwrap();
    let original = [(2, 6..11, EnZa)];
    let changed = [(0, 3..8, EnCa), (2, 6..11, EnZa)];
    let australian = [(1, 0..5, EnAu), (2, 6..11, EnZa)];
    for format in formats().filter(|f| f.app() == Doc) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        check_contents(&blank, Doc, None)?;
        let mixed = blank.model().order()[0];
        let initial = doc.edit(blank.version(), |tx| {
            tx.replace(mixed, Object::Paragraph("初color colour".into()))?;
            tx.set_text_format(mixed, 3..8, language("en-PH"))?;
            tx.set_text_format(mixed, 9..15, language("en-IN"))?;
            tx.insert(Object::Paragraph("color".into()))?;
            let last = tx.insert(Object::Paragraph("hello wrold".into()))?;
            tx.set_text_format(last, 0..11, language("en-ZW"))
        })?;
        let mut cache = SpellingCache::default();
        let order = initial.model().order();
        check(&mut cache, &engine, &initial, EnAu, order, &australian)?;
        check(&mut cache, &engine, &initial, EnUs, &order[1..2], &original)?;
        let edited = doc.edit(initial.version(), |tx| {
            tx.set_text_format(mixed, 3..8, language("en-CA"))
        })?;
        check(&mut cache, &engine, &edited, EnUs, &[mixed], &changed)?;
        let undone = doc.undo(edited.version())?;
        assert_eq!(undone.content_id(), initial.content_id());
        check(&mut cache, &engine, &undone, EnUs, &[mixed], &original)?;
        let redone = doc.redo(undone.version())?;
        assert_eq!(redone.content_id(), edited.content_id());
        check(&mut cache, &engine, &redone, EnUs, &[mixed], &changed)?;

        let encoded = session.encode(&redone, SaveTarget::NewFile)?;
        session.close(id)?;
        let saved = session.open_bytes(&encoded)?;
        assert_eq!(session.input(saved)?, Input::Document(format));
        let doc = session.document(saved)?;
        let reopened = doc.snapshot()?;
        assert!(!doc.is_modified()?);
        let order = reopened.model().order();
        assert_eq!(order.len(), 3);
        for (&before, &after) in redone.model().order().iter().zip(order) {
            assert_eq!(
                reopened.model().object(after)?,
                redone.model().object(before)?
            );
            assert_eq!(
                reopened.model().text_formats(after)?,
                redone.model().text_formats(before)?
            );
        }
        check(&mut cache, &engine, &reopened, EnUs, order, &changed)?;
        let issue = &cache.current().unwrap().report.issues[0];
        let repaired = doc.edit(issue.version, |tx| {
            tx.set_text_format(issue.paragraph, issue.bytes.clone(), language("en-PH"))
        })?;
        check(&mut cache, &engine, &repaired, EnUs, &order[..1], &original)?;
        check(
            &mut cache,
            &engine,
            &repaired,
            EnAu,
            &order[1..2],
            &australian,
        )?;
        let second = doc.edit(repaired.version(), |tx| {
            tx.set_text_format(order[0], 9..15, language("en-US"))
        })?;
        let shifted = [(0, 9..15, EnUs), (1, 0..5, EnAu), (2, 6..11, EnZa)];
        check(&mut cache, &engine, &second, EnAu, &order[..1], &shifted)?;
        let encoded = session.encode(&second, SaveTarget::NewFile)?;
        session.close(saved)?;
        let saved = session.open_bytes(&encoded)?;
        let latest = session.document(saved)?.snapshot()?;
        check(
            &mut cache,
            &engine,
            &latest,
            EnAu,
            latest.model().order(),
            &shifted,
        )?;
        session.close(saved)?;
    }
    Ok(())
}
