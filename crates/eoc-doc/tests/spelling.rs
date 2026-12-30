use eoc_doc::{
    Spelling, SpellingError, SpellingLanguage,
    SpellingLanguage::{EnAu, EnCa, EnGb, EnUs, EnZa},
    SpellingReport, SpellingSpan,
};
use eoc_model::{Affinity, Document, EditTarget, Format, Model, ModelError, Object, ObjectId};

type Result<T> = std::result::Result<T, SpellingError>;

const LANGUAGES: [SpellingLanguage; 5] = [EnUs, EnGb, EnCa, EnAu, EnZa];
const WORDS: &str = "the\ntea\nten\nwith\nwit\ndog\ndogs\ndog's\ndon't\nO'Neil\nEOC\nX-ray\n";

fn paragraph(text: &str) -> Result<(Document, ObjectId)> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text.into()))?;
    Ok((Document::new(model)?, id))
}

fn words(report: &SpellingReport) -> Vec<&str> {
    report
        .issues
        .iter()
        .map(|item| item.word.as_str())
        .collect()
}

#[test]
fn each_language_uses_its_own_list_and_only_the_selected_spans_override_the_default() -> Result<()>
{
    let lists = ["color", "colour", "metre", "tyre", "braai"];
    let tags = ["en-US", "en-GB", "en-CA", "en-AU", "en-ZA"];
    let mut engine = Spelling::default();
    let mut text = String::new();
    let mut spans = Vec::new();
    for ((language, tag), word) in LANGUAGES.into_iter().zip(tags).zip(lists) {
        assert_eq!(language.tag(), tag);
        assert_eq!(
            SpellingLanguage::from_tag(&tag.to_uppercase()),
            Some(language)
        );
        engine.load(language, word)?;
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(word);
        spans.push(SpellingSpan {
            bytes: start..text.len(),
            language,
        });
    }
    assert_eq!(SpellingLanguage::from_tag("fr-FR"), None);
    assert_eq!(engine.available(), LANGUAGES);
    let (document, id) = paragraph(&text)?;
    let snapshot = document.snapshot()?;
    let mixed = engine.check(&snapshot, id, EnUs, &spans[1..])?;
    assert!(mixed.issues.is_empty() && mixed.missing.is_empty());
    let changed = engine.check(&snapshot, id, EnGb, &spans[1..])?;
    assert_eq!(words(&changed), ["color"]);
    assert_eq!(changed.issues[0].language, EnGb);
    assert_eq!(engine.suggest(&changed.issues[0], 1), ["colour"]);
    for (index, language) in LANGUAGES.into_iter().enumerate() {
        let report = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(report.issues.len(), 4);
        assert!(
            report
                .issues
                .iter()
                .all(|item| item.language == language && item.word != lists[index])
        );
    }
    assert_eq!(document.snapshot()?.version(), snapshot.version());
    assert_eq!(mixed, engine.check(&snapshot, id, EnUs, &spans[1..])?);
    let (joined, object) = paragraph("color-colour")?;
    let snapshot = joined.snapshot()?;
    let gb = [SpellingSpan {
        bytes: 6..12,
        language: EnGb,
    }];
    assert!(
        engine
            .check(&snapshot, object, EnUs, &gb)?
            .issues
            .is_empty()
    );
    assert_eq!(
        words(&engine.check(&snapshot, object, EnUs, &[])?),
        ["colour"]
    );
    Ok(())
}

#[test]
fn unavailable_lists_are_reported_without_rechecking_their_words_in_another_language() -> Result<()>
{
    let (document, id) = paragraph("Teh wiht")?;
    let snapshot = document.snapshot()?;
    let mut engine = Spelling::default();
    let span = SpellingSpan {
        bytes: 4..8,
        language: EnZa,
    };
    let both = engine.check(&snapshot, id, EnUs, std::slice::from_ref(&span))?;
    assert_eq!(both.missing, [EnUs, EnZa]);
    assert!(both.available.is_empty() && both.issues.is_empty());
    engine.load(EnUs, WORDS)?;
    let partial = engine.check(&snapshot, id, EnUs, &[span])?;
    assert_eq!(partial.available, [EnUs]);
    assert_eq!(partial.missing, [EnZa]);
    assert_eq!(words(&partial), ["Teh"]);
    let full = engine.check(
        &snapshot,
        id,
        EnZa,
        &[SpellingSpan {
            bytes: 0..8,
            language: EnUs,
        }],
    )?;
    assert!(full.missing.is_empty());
    assert_eq!(words(&full), ["Teh", "wiht"]);
    Ok(())
}

#[test]
fn doc_12_suggestions_replace_only_the_chosen_word_at_the_checked_version() -> Result<()> {
    let mut engine = Spelling::default();
    engine.load(EnUs, WORDS)?;
    let (document, id) = paragraph("Teh wiht")?;
    let initial = document.snapshot()?;
    let base = document.edit(initial.version(), |tx| {
        tx.set_text_format(
            id,
            0..1,
            Format {
                bold: Some(true),
                ..Format::default()
            },
        )
    })?;
    let report = engine.check(&base, id, EnUs, &[])?;
    assert_eq!(words(&report), ["Teh", "wiht"]);
    let first = &report.issues[0];
    let second = &report.issues[1];
    assert_eq!(first.bytes, 0..3);
    assert_eq!(second.bytes, 4..8);
    assert_eq!(first.paragraph, id);
    assert_eq!(first.version, base.version());
    assert!(engine.suggest(first, 0).is_empty());
    let choices = engine.suggest(first, 3);
    assert_eq!(choices, ["The", "Tea", "Ten"]);
    assert_eq!(engine.suggest(second, 1), ["with"]);
    let fixed = document.edit(first.version, |tx| {
        tx.replace_utf8(
            EditTarget::Object(first.paragraph),
            &[(first.bytes.clone(), &choices[0])],
        )
    })?;
    assert_eq!(
        fixed.model().object(id)?,
        &Object::Paragraph("The wiht".into())
    );
    assert_eq!(words(&engine.check(&fixed, id, EnUs, &[])?), ["wiht"]);
    assert!(matches!(
        document.edit(second.version, |_| Ok(())),
        Err(ModelError::StaleRevision { .. })
    ));
    let undo = document.undo(fixed.version())?;
    assert_eq!(undo.model().object(id)?, base.model().object(id)?);
    assert_eq!(
        undo.model().text_formats(id)?,
        base.model().text_formats(id)?
    );
    Ok(())
}

#[test]
fn ignore_once_and_ignore_all_do_not_leak_to_another_document_or_language() -> Result<()> {
    let mut engine = Spelling::default();
    for language in LANGUAGES {
        engine.load(language, WORDS)?;
    }
    let (document, id) = paragraph("wiht wiht")?;
    let (other, peer) = paragraph("wiht wiht")?;
    let snapshot = document.snapshot()?;
    for language in LANGUAGES {
        let report = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(words(&report), ["wiht", "wiht"]);
        engine.ignore_once(&report.issues[0]);
        let single = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(single.issues, report.issues[1..]);
        assert_eq!(single.issues[0].bytes, 5..9);
        engine.ignore_all(&report.issues[0]);
        assert!(
            engine
                .check(&snapshot, id, language, &[])?
                .issues
                .is_empty()
        );
        assert_eq!(
            engine
                .check(&other.snapshot()?, peer, language, &[])?
                .issues
                .len(),
            2
        );
    }
    let changed = document.edit(snapshot.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "Wiht ")])
    })?;
    assert!(engine.check(&changed, id, EnUs, &[])?.issues.is_empty());
    engine.clear_ignored();
    assert_eq!(
        words(&engine.check(&changed, id, EnUs, &[])?),
        ["Wiht", "wiht", "wiht"]
    );
    Ok(())
}

#[test]
fn dictionary_replacement_is_atomic_and_keeps_the_separate_user_vocabulary() -> Result<()> {
    let mut engine = Spelling::default();
    let (document, id) = paragraph("Teh wiht")?;
    let snapshot = document.snapshot()?;
    for language in LANGUAGES {
        engine.load(language, "\u{feff}the\r\nwith\r\nthe\r\n")?;
        assert!(engine.add_user_word(language, "wiht")?);
        assert!(!engine.add_user_word(language, "wiht")?);
        assert_eq!(
            engine.add_user_word(language, "the with"),
            Err(SpellingError::InvalidEntry { line: 1 })
        );
        assert_eq!(
            engine.load(language, "Teh\nwith/A"),
            Err(SpellingError::InvalidEntry { line: 2 })
        );
        assert_eq!(
            engine.load(language, "\r\n"),
            Err(SpellingError::EmptyDictionary)
        );
        let report = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(words(&report), ["Teh"]);
        assert_eq!(engine.suggest(&report.issues[0], 1), ["The"]);
        engine.load(language, WORDS)?;
        assert_eq!(engine.user_words(language).collect::<Vec<_>>(), ["wiht"]);
        assert_eq!(words(&engine.check(&snapshot, id, language, &[])?), ["Teh"]);
        assert!(engine.remove_user_word(language, "wiht"));
        assert!(!engine.remove_user_word(language, "wiht"));
        assert_eq!(
            words(&engine.check(&snapshot, id, language, &[])?),
            ["Teh", "wiht"]
        );
    }
    Ok(())
}

#[test]
fn apostrophes_case_forms_and_hyphenated_words_keep_original_grapheme_positions() -> Result<()> {
    let text = "甲‘The’ THE tHe EOC eoc Dog’s dogs' doggs don't don’t do’nt O’Neil o’neil X-ray wi\u{ad}th the‑wiht wiht‐the the-dog乙";
    let (document, id) = paragraph(text)?;
    let snapshot = document.snapshot()?;
    let mut engine = Spelling::default();
    for language in LANGUAGES {
        engine.load(language, WORDS)?;
        let report = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(
            words(&report),
            ["tHe", "eoc", "doggs", "do’nt", "o’neil", "wiht", "wiht"]
        );
        for item in &report.issues {
            assert_eq!(&text[item.bytes.clone()], item.word);
            let target = EditTarget::Object(item.paragraph);
            snapshot.anchor_utf8(target, item.bytes.start, Affinity::After)?;
            snapshot.anchor_utf8(target, item.bytes.end, Affinity::Before)?;
        }
        assert_eq!(engine.suggest(&report.issues[0], 1), ["the"]);
        assert_eq!(engine.suggest(&report.issues[1], 1), ["EOC"]);
        assert!(
            engine
                .suggest(&report.issues[2], 5)
                .iter()
                .any(|s| s == "dogs")
        );
        assert_eq!(engine.suggest(&report.issues[3], 1), ["don’t"]);
        assert_eq!(engine.suggest(&report.issues[4], 1), ["O’Neil"]);
        assert_eq!(report.issues[5].bytes.start, text.find("wiht").unwrap());
        assert_eq!(report.issues[6].bytes.start, text.rfind("wiht").unwrap());
    }
    Ok(())
}

#[test]
fn invalid_language_boundaries_cannot_cut_utf8_or_a_combining_cluster() -> Result<()> {
    let text = "e\u{301} wiht";
    let (document, id) = paragraph(text)?;
    let snapshot = document.snapshot()?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "e\u{301}\nwith")?;
    engine.load(EnGb, "wiht")?;
    let span = |bytes| SpellingSpan {
        bytes,
        language: EnGb,
    };
    for bytes in [0..1, 0..2, 1..3, 3..3, 4..9] {
        assert_eq!(
            engine.check(&snapshot, id, EnUs, &[span(bytes)]),
            Err(SpellingError::InvalidSpan { index: 0 })
        );
    }
    assert_eq!(
        engine.check(&snapshot, id, EnUs, &[span(0..4), span(3..8)]),
        Err(SpellingError::InvalidSpan { index: 1 })
    );
    assert!(
        engine
            .check(&snapshot, id, EnUs, &[span(4..8)])?
            .issues
            .is_empty()
    );
    let report = engine.check(&snapshot, id, EnUs, &[span(5..8)])?;
    assert_eq!(report.issues[0].bytes, 4..8);
    assert_eq!(report.issues[0].language, EnUs);
    Ok(())
}
