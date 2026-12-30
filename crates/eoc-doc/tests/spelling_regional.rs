use eoc_doc::{
    Spelling, SpellingError, SpellingLanguage,
    SpellingLanguage::{EnAu, EnCa, EnGb, EnUs, EnZa},
    SpellingReport, SpellingSpan,
};
use eoc_model::{Document, EditTarget, Model, Object, ObjectId};

type Result<T> = std::result::Result<T, SpellingError>;

const REGIONS: [SpellingLanguage; 5] = [EnUs, EnGb, EnCa, EnAu, EnZa];

fn paragraph(text: &str) -> Result<(Document, ObjectId)> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text.into()))?;
    Ok((Document::new(model)?, id))
}

fn words(report: &SpellingReport) -> Vec<&str> {
    report
        .issues
        .iter()
        .map(|issue| issue.word.as_str())
        .collect()
}

#[test]
fn bundled_variants_select_local_corrections_for_defaults_and_spans() -> Result<()> {
    let engine = Spelling::bundled()?;
    assert_eq!(engine.available(), REGIONS);
    let mut mixed = String::new();
    let mut spans = Vec::new();
    for (language, native, typo, correction, other) in [
        (
            EnUs,
            "color center organize traveling",
            "colro",
            "color",
            "colour organise travelling",
        ),
        (
            EnGb,
            "colour centre organise travelling",
            "coluor",
            "colour",
            "color organize traveling",
        ),
        (
            EnCa,
            "colour centre organize travelling",
            "coluor",
            "colour",
            "color organise traveling",
        ),
        (
            EnAu,
            "colour centre organise travelling",
            "coluor",
            "colour",
            "color organize traveling",
        ),
        (
            EnZa,
            "colour centre organise travelling ubuntu lekker braai",
            "coluor",
            "colour",
            "color organize traveling",
        ),
    ] {
        let text = format!("{native} {typo}");
        let (document, id) = paragraph(&text)?;
        let snapshot = document.snapshot()?;
        let report = engine.check(&snapshot, id, language, &[])?;
        assert!(report.missing.is_empty());
        assert_eq!(words(&report), [typo], "{language:?}");
        let issue = &report.issues[0];
        assert_eq!(issue.language, language);
        assert_eq!(engine.suggest(issue, 1), [correction]);
        let candidates = engine.suggest(issue, 8);
        assert_eq!(candidates.first().map(String::as_str), Some(correction));
        assert_eq!(engine.suggest(issue, 8), candidates);
        let fixed = document.edit(snapshot.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(issue.bytes.clone(), correction)])
        })?;
        assert!(engine.check(&fixed, id, language, &[])?.issues.is_empty());
        let (document, id) = paragraph(other)?;
        let report = engine.check(&document.snapshot()?, id, language, &[])?;
        assert_eq!(
            words(&report),
            other.split_whitespace().collect::<Vec<_>>(),
            "{language:?}"
        );
        if !mixed.is_empty() {
            mixed.push(' ');
        }
        let start = mixed.len();
        mixed.push_str(native);
        spans.push(SpellingSpan {
            bytes: start..mixed.len(),
            language,
        });
    }
    let (document, id) = paragraph(&mixed)?;
    let snapshot = document.snapshot()?;
    assert!(engine.check(&snapshot, id, EnUs, &spans)?.issues.is_empty());
    let changed = engine.check(&snapshot, id, EnGb, &spans[1..])?;
    assert!(changed.issues.iter().any(|item| item.word == "color"));
    assert!(
        changed
            .issues
            .iter()
            .all(|item| item.language == EnGb && item.bytes.end <= spans[0].bytes.end)
    );
    let (document, id) = paragraph(
        "braai braaied braaiing braais lekker ubuntu KwaZulu‐Natal KWAZULU‑NATAL isiXhosa",
    )?;
    let snapshot = document.snapshot()?;
    assert!(engine.check(&snapshot, id, EnZa, &[])?.issues.is_empty());
    assert!(
        engine
            .check(&snapshot, id, EnGb, &[])?
            .issues
            .iter()
            .any(|issue| issue.word == "lekker")
    );
    let (document, id) = paragraph("isixhosa")?;
    let report = engine.check(&document.snapshot()?, id, EnZa, &[])?;
    assert_eq!(words(&report), ["isixhosa"]);
    assert_eq!(engine.suggest(&report.issues[0], 1), ["isiXhosa"]);
    Ok(())
}

#[test]
fn bundled_entries_keep_case_possessives_inflections_and_original_utf8_boundaries() -> Result<()> {
    let engine = Spelling::bundled()?;
    let text = "the The THE London LONDON dogs dogs' dog's Dog’s dogʼs don't Don’t DON＇T wi\u{ad}th mother-in-law the‑dog dog‐the run runs ran running children child’s café cafés café’s ‘spelilng’ SPELILNG do’nt the‑wiht sPelling runned london";
    let (document, id) = paragraph(text)?;
    let snapshot = document.snapshot()?;
    for language in REGIONS {
        let report = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(
            words(&report),
            [
                "spelilng", "SPELILNG", "do’nt", "wiht", "sPelling", "runned", "london"
            ],
            "{language:?}"
        );
        for issue in &report.issues {
            assert_eq!(&text[issue.bytes.clone()], issue.word);
            assert_eq!(issue.bytes.start, text.find(&issue.word).unwrap());
        }
        for (issue, expected) in report.issues.iter().zip(["spelling", "SPELLING", "don’t"]) {
            assert_eq!(engine.suggest(issue, 1), [expected]);
        }
        assert_eq!(engine.suggest(&report.issues[3], 2), ["whit", "with"]);
        assert_eq!(engine.suggest(&report.issues[4], 1), ["spelling"]);
        assert_eq!(engine.suggest(&report.issues[6], 1), ["London"]);
    }
    Ok(())
}

#[test]
fn user_entries_and_ignores_do_not_override_other_bundled_regions_or_documents() -> Result<()> {
    let mut engine = Spelling::bundled()?;
    let text = "wiht’s WIHT'S wihtʼs";
    let (document, id) = paragraph(text)?;
    let (peer, other) = paragraph(text)?;
    let base = document.snapshot()?;
    let peer = peer.snapshot()?;
    let edited = document.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "the ")])
    })?;
    for (index, language) in REGIONS.into_iter().enumerate() {
        let next = REGIONS[(index + 1) % REGIONS.len()];
        let report = engine.check(&base, id, language, &[])?;
        assert_eq!(words(&report), ["wiht’s", "WIHT'S", "wihtʼs"]);
        engine.ignore_once(&report.issues[0]);
        assert_eq!(
            engine.check(&base, id, language, &[])?.issues,
            report.issues[1..]
        );
        assert_eq!(engine.check(&edited, id, language, &[])?.issues.len(), 3);
        engine.ignore_all(&report.issues[1]);
        assert!(engine.check(&edited, id, language, &[])?.issues.is_empty());
        assert_eq!(engine.check(&base, id, next, &[])?.issues.len(), 3);
        assert_eq!(engine.check(&peer, other, language, &[])?.issues.len(), 3);
        engine.clear_ignored();
        assert_eq!(engine.check(&base, id, language, &[])?, report);
        assert!(engine.add_user_word(language, "wiht’s")?);
        assert!(!engine.add_user_word(language, "wiht's")?);
        assert_eq!(engine.user_words(language).collect::<Vec<_>>(), ["wiht's"]);
        assert!(engine.check(&edited, id, language, &[])?.issues.is_empty());
        assert!(engine.check(&peer, other, language, &[])?.issues.is_empty());
        assert_eq!(engine.check(&base, id, next, &[])?.issues.len(), 3);
        let (misspelled, object) = paragraph("wiht’ss")?;
        let check = engine.check(&misspelled.snapshot()?, object, language, &[])?;
        assert_eq!(words(&check), ["wiht’ss"]);
        assert_eq!(engine.suggest(&check.issues[0], 1), ["wiht’s"]);
        assert!(engine.remove_user_word(language, "wihtʼs"));
        assert_eq!(engine.check(&base, id, language, &[])?, report);
    }
    Ok(())
}

#[test]
fn replacing_and_unloading_local_lists_preserves_user_words_and_restores_both_bundled_layers()
-> Result<()> {
    let mut engine = Spelling::bundled()?;
    let fresh = Spelling::bundled()?;
    for (index, language) in REGIONS.into_iter().enumerate() {
        let next = REGIONS[(index + 1) % REGIONS.len()];
        let native = if language == EnUs { "color" } else { "colour" };
        let (document, id) = paragraph(&format!("the {native} wiht wiht’s doggs spelilng"))?;
        let snapshot = document.snapshot()?;
        let original = engine.check(&snapshot, id, language, &[])?;
        let other = engine.check(&snapshot, id, next, &[])?;
        assert_eq!(words(&original), ["wiht", "wiht’s", "doggs", "spelilng"]);
        engine.load_user_words(language, "wiht’s\r\ndoggs\r\nwiht's\r\n")?;
        assert_eq!(
            engine.user_words(language).collect::<Vec<_>>(),
            ["doggs", "wiht's"]
        );
        assert_eq!(
            words(&engine.check(&snapshot, id, language, &[])?),
            ["wiht", "spelilng"]
        );
        engine.load(language, "wiht")?;
        let local = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(words(&local), ["the", native, "spelilng"]);
        assert!(engine.suggest(&local.issues[2], 5).is_empty());
        assert_eq!(
            engine.load_user_words(language, "the\nwith/A"),
            Err(SpellingError::InvalidEntry { line: 2 })
        );
        assert_eq!(
            engine.load(language, "the\nwith/A"),
            Err(SpellingError::InvalidEntry { line: 2 })
        );
        assert_eq!(engine.check(&snapshot, id, language, &[])?, local);
        assert_eq!(engine.check(&snapshot, id, next, &[])?, other);
        assert_eq!(fresh.check(&snapshot, id, language, &[])?, original);
        assert!(engine.unload(language));
        assert!(!engine.unload(language));
        assert_eq!(engine.available(), REGIONS);
        let restored = engine.check(&snapshot, id, language, &[])?;
        assert_eq!(words(&restored), ["wiht", "spelilng"]);
        assert_eq!(engine.suggest(&restored.issues[1], 1), ["spelling"]);
        engine.load_user_words(language, "")?;
        assert!(engine.user_words(language).next().is_none());
        assert_eq!(engine.check(&snapshot, id, language, &[])?, original);
    }
    Ok(())
}
