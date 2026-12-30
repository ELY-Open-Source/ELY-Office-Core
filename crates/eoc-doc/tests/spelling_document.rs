use std::ops::Range;

use eoc_doc::{
    Spelling, SpellingCache, SpellingError, SpellingLanguage,
    SpellingLanguage::{EnAu, EnCa, EnGb, EnUs, EnZa},
};
use eoc_model::{
    CharacterStyle, DiagnosticKind, Document, EditTarget, Format, Location, Model, ModelError,
    NamedStyle, Object, ObjectId, ParagraphProperties, Snapshot, Style, StyleKind, Typing,
    WordSettings,
};

type Result<T> = std::result::Result<T, SpellingError>;

fn dictionaries() -> Result<Spelling> {
    let mut engine = Spelling::default();
    for (language, word) in [
        (EnUs, "color"),
        (EnGb, "colour"),
        (EnCa, "metre"),
        (EnAu, "tyre"),
        (EnZa, "braai"),
    ] {
        engine.load(language, word)?;
    }
    Ok(engine)
}

fn lang(tag: &str) -> Format {
    Format {
        language: Some(tag.into()),
        ..Format::default()
    }
}

fn style(tag: &str) -> Style {
    Style {
        format: lang(tag),
        ..Style::default()
    }
}

fn paragraph(model: &mut Model, text: &str) -> Result<ObjectId> {
    Ok(model.insert(Object::Paragraph(text.into()))?)
}

#[track_caller]
fn check(
    cache: &mut SpellingCache,
    engine: &Spelling,
    snapshot: &Snapshot,
    host: SpellingLanguage,
    rechecked: &[ObjectId],
    issues: &[(ObjectId, Range<usize>, SpellingLanguage)],
) -> Result<()> {
    let result = cache.refresh_document(engine, snapshot, host)?;
    assert_eq!(result.version, snapshot.version());
    assert_eq!(result.rechecked, rechecked);
    assert_eq!(result.report.available, engine.available());
    assert!(result.report.missing.is_empty());
    assert_eq!(result.report.issues.len(), issues.len());
    for (actual, (id, bytes, language)) in result.report.issues.iter().zip(issues) {
        let text = EditTarget::Object(*id).text(snapshot.model())?;
        assert_eq!(actual.version, snapshot.version());
        assert_eq!(actual.paragraph, *id);
        assert_eq!(actual.bytes, *bytes);
        assert_eq!(actual.language, *language);
        assert_eq!(actual.word, &text[bytes.clone()]);
    }
    Ok(())
}

#[test]
fn changing_paragraph_and_character_ancestors_respects_direct_language_and_history() -> Result<()> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        default_format: lang("en-US"),
        theme_language: Some("en-JM".into()),
        ..WordSettings::default()
    })?;
    let base =
        model.insert_named_style(NamedStyle::new("P1", StyleKind::Paragraph), style("en-GB"))?;
    let child = model.insert_named_style(
        NamedStyle::new("P2", StyleKind::Paragraph),
        Style {
            parent: Some(base),
            ..Style::default()
        },
    )?;
    let role =
        model.insert_named_style(NamedStyle::new("T1", StyleKind::Character), style("en-AU"))?;
    let character = model.insert_named_style(
        NamedStyle::new("T2", StyleKind::Character),
        Style {
            parent: Some(role),
            ..Style::default()
        },
    )?;
    let plain = paragraph(&mut model, "color")?;
    let mixed = paragraph(&mut model, "colour tyre metre")?;
    let inherited = paragraph(&mut model, "colour")?;
    let marked = paragraph(&mut model, "tyre")?;
    let direct = paragraph(&mut model, "braai")?;
    for id in [mixed, inherited, marked, direct] {
        model.set_style(id, Some(child))?;
    }
    for (id, bytes) in [(mixed, 7..17), (marked, 0..4), (direct, 0..5)] {
        model.set_paragraph_properties(
            id,
            ParagraphProperties {
                characters: vec![CharacterStyle {
                    style: character,
                    bytes,
                }],
                mark: lang("en-NZ"),
                ..ParagraphProperties::default()
            },
        )?;
    }
    model.set_text_format(mixed, 12..17, lang("en-CA"))?;
    model.set_text_format(direct, 0..5, lang("en-NA"))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let engine = dictionaries()?;
    let mut cache = SpellingCache::default();
    let ids = [plain, mixed, inherited, marked, direct];
    assert_eq!(initial.model().document_language(), Some("en-US"));
    check(&mut cache, &engine, &initial, EnZa, &ids, &[])?;
    check(&mut cache, &engine, &initial, EnGb, &[], &[])?;

    let alias = doc.edit(initial.version(), |tx| {
        tx.update_style(base, style("en-IN"))?;
        tx.set_text_format(
            mixed,
            8..10,
            Format {
                bold: Some(true),
                ..Format::default()
            },
        )
    })?;
    check(&mut cache, &engine, &alias, EnUs, &[], &[])?;
    let paragraphs = doc.edit(alias.version(), |tx| tx.update_style(base, style("en-PH")))?;
    let p = [(mixed, 0..6, EnUs), (inherited, 0..6, EnUs)];
    check(
        &mut cache,
        &engine,
        &paragraphs,
        EnGb,
        &[mixed, inherited],
        &p,
    )?;

    let roles = doc.edit(paragraphs.version(), |tx| {
        tx.update_style(role, style("en-MW"))
    })?;
    let r = [
        (mixed, 0..6, EnUs),
        (mixed, 7..11, EnZa),
        (inherited, 0..6, EnUs),
        (marked, 0..4, EnZa),
    ];
    check(&mut cache, &engine, &roles, EnGb, &[mixed, marked], &r)?;
    let cleared = doc.edit(roles.version(), |tx| {
        tx.set_text_format(mixed, 12..17, Format::default())
    })?;
    let mut c = r.to_vec();
    c.insert(2, (mixed, 12..17, EnZa));
    check(&mut cache, &engine, &cleared, EnGb, &[mixed], &c)?;
    let undo_direct = doc.undo(cleared.version())?;
    check(&mut cache, &engine, &undo_direct, EnGb, &[mixed], &r)?;
    let undo_role = doc.undo(undo_direct.version())?;
    check(&mut cache, &engine, &undo_role, EnGb, &[mixed, marked], &p)?;
    let redo_role = doc.redo(undo_role.version())?;
    check(&mut cache, &engine, &redo_role, EnGb, &[mixed, marked], &r)?;
    let redo_direct = doc.redo(redo_role.version())?;
    check(&mut cache, &engine, &redo_direct, EnGb, &[mixed], &c)?;
    assert_eq!(
        initial.model().resolve_style(child)?.language.as_deref(),
        Some("en-GB")
    );
    assert_eq!(
        initial
            .model()
            .resolve_style(character)?
            .language
            .as_deref(),
        Some("en-AU")
    );
    Ok(())
}

#[test]
fn explicit_document_language_precedes_word_defaults_until_cleared() -> Result<()> {
    let engine = dictionaries()?;
    for clear in [false, true] {
        let mut model = Model::default();
        model.set_document_language(Some("en-GB".into()))?;
        model.set_word_settings(WordSettings {
            default_format: lang("en-US"),
            ..WordSettings::default()
        })?;
        assert_eq!(
            model.set_document_language(Some(" ".into())),
            Err(ModelError::InvalidLocation)
        );
        assert_eq!(model.document_language(), Some("en-GB"));
        if clear {
            model.set_document_language(None)?;
            assert_eq!(model.document_language(), Some("en-US"));
        }
        let unmarked = paragraph(&mut model, "colour")?;
        let inherited = paragraph(&mut model, "colour")?;
        let explicit = paragraph(&mut model, "color")?;
        let direct = paragraph(&mut model, "color")?;
        let plain = model.insert_named_style(
            NamedStyle::new("P1", StyleKind::Paragraph),
            Style::default(),
        )?;
        let us = model
            .insert_named_style(NamedStyle::new("P2", StyleKind::Paragraph), style("en-US"))?;
        model.set_style(inherited, Some(plain))?;
        model.set_style(explicit, Some(us))?;
        model.set_text_format(direct, 0..5, lang("en-US"))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let mut cache = SpellingCache::default();
        let expected = [(unmarked, 0..6, EnUs), (inherited, 0..6, EnUs)];
        let issues = if clear { &expected[..] } else { &[] };
        check(
            &mut cache,
            &engine,
            &snapshot,
            EnZa,
            snapshot.model().order(),
            issues,
        )?;
        check(&mut cache, &engine, &snapshot, EnCa, &[], issues)?;
    }
    Ok(())
}

#[test]
fn host_switches_only_affect_word_starts_without_a_language_declaration() -> Result<()> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        theme_language: Some("en-JM".into()),
        ..WordSettings::default()
    })?;
    let plain = paragraph(&mut model, "color")?;
    let gb = paragraph(&mut model, "colour")?;
    let compound = paragraph(&mut model, "color-colour")?;
    let za = paragraph(&mut model, "braai")?;
    model.set_text_format(gb, 0..6, lang("en-IN"))?;
    model.set_text_format(compound, 6..12, lang("en-NZ"))?;
    model.set_text_format(za, 0..5, lang("en-ZW"))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    assert_eq!(initial.model().document_language(), None);
    let mut cache = SpellingCache::default();
    let engine = dictionaries()?;
    check(
        &mut cache,
        &engine,
        &initial,
        EnUs,
        initial.model().order(),
        &[],
    )?;
    let changed = [(plain, 0..5, EnGb), (compound, 0..5, EnGb)];
    check(
        &mut cache,
        &engine,
        &initial,
        EnGb,
        &[plain, compound],
        &changed,
    )?;
    let declared = doc.edit(initial.version(), |tx| {
        tx.set_text_format(plain, 0..5, lang("en-PH"))?;
        tx.set_text_format(gb, 0..6, lang("en-IE"))
    })?;
    check(
        &mut cache,
        &engine,
        &declared,
        EnGb,
        &[plain],
        &changed[1..],
    )?;
    check(&mut cache, &engine, &declared, EnUs, &[compound], &[])?;
    let undo = doc.undo(declared.version())?;
    check(&mut cache, &engine, &undo, EnUs, &[], &[])?;
    check(
        &mut cache,
        &engine,
        &undo,
        EnGb,
        &[plain, compound],
        &changed,
    )?;
    Ok(())
}

#[test]
fn contiguous_typing_moves_language_spans_and_issues_in_utf8_and_undo_restores_both() -> Result<()>
{
    let mut model = Model::default();
    model.set_document_language(Some("en-US".into()))?;
    let mixed = paragraph(&mut model, "color colour")?;
    let plain = paragraph(&mut model, "color")?;
    model.set_text_format(mixed, 6..12, lang("en-CA"))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let engine = dictionaries()?;
    let mut cache = SpellingCache::default();
    let target = EditTarget::Object(mixed);
    let mut typing = Typing::default();
    let verify = |cache: &mut SpellingCache,
                  state: &Snapshot,
                  offset,
                  expected: &[ObjectId]|
     -> Result<()> {
        let bytes = 6 + offset..12 + offset;
        let runs = state.model().text_formats(mixed)?;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].bytes, bytes);
        assert_eq!(runs[0].format.language.as_deref(), Some("en-CA"));
        check(
            cache,
            &engine,
            state,
            EnGb,
            expected,
            &[(mixed, bytes, EnCa)],
        )
    };
    verify(&mut cache, &initial, 0, &[mixed, plain])?;
    let first = doc.type_utf8(initial.version(), target, 0, "初", &mut typing)?;
    verify(&mut cache, &first, "初".len(), &[mixed])?;
    let next = doc.type_utf8(first.version(), target, "初".len(), "甲", &mut typing)?;
    verify(&mut cache, &next, "初甲".len(), &[mixed])?;
    let undo = doc.undo(next.version())?;
    assert_eq!(undo.content_id(), initial.content_id());
    verify(&mut cache, &undo, 0, &[mixed])?;
    let redo = doc.redo(undo.version())?;
    assert_eq!(redo.content_id(), next.content_id());
    verify(&mut cache, &redo, "初甲".len(), &[mixed])?;
    assert_eq!(target.text(initial.model())?, "color colour");
    Ok(())
}

#[test]
fn unsupported_tags_preserve_the_previous_report_and_distinguish_an_absent_dictionary() -> Result<()>
{
    let mut engine = Spelling::default();
    engine.load(EnUs, "color")?;
    engine.load(EnGb, "colour")?;
    let mut model = Model::default();
    model.set_document_language(Some("en-US".into()))?;
    let plain = paragraph(&mut model, "color")?;
    let mixed = paragraph(&mut model, "初color-colour")?;
    let second = "初color-".len().."初color-colour".len();
    model.set_text_format(mixed, second.clone(), lang("en-GB"))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let mut cache = SpellingCache::default();
    check(&mut cache, &engine, &initial, EnZa, &[plain, mixed], &[])?;
    let previous = cache.current().unwrap().clone();

    let unknown = doc.edit(initial.version(), |tx| {
        tx.set_text_format(mixed, second.clone(), lang("fr-FR"))
    })?;
    assert_eq!(
        cache.refresh_document(&engine, &unknown, EnGb),
        Err(SpellingError::UnsupportedLanguage {
            paragraph: Some(mixed),
            byte: second.start,
            tag: "fr-FR".into(),
            available: vec![EnUs, EnGb],
        })
    );
    assert_eq!(cache.current(), Some(&previous));
    let mut foreign = Model::default();
    foreign.set_document_language(Some("fr-FR".into()))?;
    paragraph(&mut foreign, "colour")?;
    let other = Document::new(foreign)?.snapshot()?;
    assert_eq!(
        cache.refresh_document(&engine, &other, EnGb),
        Err(SpellingError::UnsupportedLanguage {
            paragraph: None,
            byte: 0,
            tag: "fr-FR".into(),
            available: vec![EnUs, EnGb],
        })
    );
    assert_eq!(cache.current(), Some(&previous));
    let absent = doc.edit(unknown.version(), |tx| {
        tx.set_text_format(mixed, second.clone(), lang("en-ZW"))
    })?;
    let pending = cache.refresh_document(&engine, &absent, EnGb)?;
    assert_eq!(pending.version, absent.version());
    assert_eq!(pending.rechecked, [mixed]);
    assert_eq!(pending.report.available, [EnUs, EnGb]);
    assert_eq!(pending.report.missing, [EnZa]);
    assert!(pending.report.issues.is_empty());
    engine.load(EnZa, "braai")?;
    check(
        &mut cache,
        &engine,
        &absent,
        EnGb,
        &[mixed],
        &[(mixed, second, EnZa)],
    )?;
    Ok(())
}

#[test]
fn loading_rejects_conflicting_document_and_word_languages_before_publishing_any_paragraph()
-> Result<()> {
    let mut model = Model::default();
    let settings = WordSettings {
        default_format: lang("en-US"),
        ..WordSettings::default()
    };
    model.set_word_settings(settings.clone())?;
    model.set_document_language(Some("en-GB".into()))?;
    let first = paragraph(&mut model, "colour")?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let engine = dictionaries()?;
    let mut cache = SpellingCache::default();
    let initial = doc.snapshot()?;
    let edited = doc.edit(initial.version(), |tx| {
        tx.set_text_format(first, 0..6, lang("en-US"))
    })?;
    assert!(matches!(
        cache.refresh_document(&engine, &edited, EnUs),
        Err(SpellingError::Model(ModelError::Restricted {
            reason: DiagnosticKind::Loading,
            ..
        }))
    ));
    assert!(cache.current().is_none());
    for (document, word) in [("en-US", "en-US"), ("en-GB", "en-CA")] {
        let mut conflict = Model::default();
        conflict.set_document_language(Some(document.into()))?;
        conflict.set_word_settings(WordSettings {
            default_format: lang(word),
            ..WordSettings::default()
        })?;
        paragraph(&mut conflict, "metre")?;
        assert_eq!(
            loader.append(&doc, conflict).err(),
            Some(ModelError::WrongDocument)
        );
        let live = doc.snapshot()?;
        assert_eq!(live.version(), edited.version());
        assert_eq!(live.model().order(), [first]);
        assert_eq!(live.model().document_language(), Some("en-GB"));
    }
    let mut end = Model::default();
    end.set_document_language(Some("en-GB".into()))?;
    end.set_word_settings(settings)?;
    let second = paragraph(&mut end, "colour")?;
    let baseline = loader.append(&doc, end)?;
    check(&mut cache, &engine, &baseline, EnUs, &[first, second], &[])?;
    let current = doc.snapshot()?;
    let direct = [(first, 0..6, EnUs)];
    check(&mut cache, &engine, &current, EnUs, &[first], &direct)?;
    let restored = doc.undo(current.version())?;
    check(&mut cache, &engine, &restored, EnUs, &[first], &[])?;
    let redone = doc.redo(restored.version())?;
    check(&mut cache, &engine, &redone, EnUs, &[first], &direct)?;
    assert!(initial.model().check_complete().is_err());
    Ok(())
}

#[test]
fn a_late_document_declaration_also_applies_to_the_initial_batch_and_its_history() -> Result<()> {
    let mut start = Model::default();
    let first = paragraph(&mut start, "colour")?;
    start.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(start, false)?;
    let before = doc.snapshot()?;
    doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(first), &[(0..6, "color")])
    })?;
    let mut end = Model::default();
    end.set_document_language(Some("en-NZ".into()))?;
    let second = paragraph(&mut end, "colour")?;
    loader.append(&doc, end)?;
    let loaded = doc.snapshot()?;
    assert_eq!(before.model().document_language(), None);
    assert_eq!(loaded.model().document_language(), Some("en-NZ"));
    let mut cache = SpellingCache::default();
    let engine = dictionaries()?;
    check(
        &mut cache,
        &engine,
        &loaded,
        EnUs,
        &[first, second],
        &[(first, 0..5, EnGb)],
    )?;
    let undo = doc.undo(loaded.version())?;
    assert_eq!(undo.model().document_language(), Some("en-NZ"));
    check(&mut cache, &engine, &undo, EnUs, &[first], &[])?;
    Ok(())
}
