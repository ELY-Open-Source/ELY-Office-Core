use eoc_model::{
    Capability, DiagnosticKind, Document, Location, Model, ModelError, ObjectId, SlideId,
    SlideSettings,
};

use super::{settings, text};

fn source() -> Location {
    Location::Source {
        part: "ppt/slides/slide1.xml".into(),
        bytes: 120..360,
        object: None,
    }
}

fn deck() -> Result<(Document, [SlideId; 2], [ObjectId; 4]), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let a = model.insert(text("0"))?;
    model.report(DiagnosticKind::UnsupportedObject, source())?;
    let b = model.insert(text("1"))?;
    let second = model.begin_slide()?;
    let c = model.insert(text("2"))?;
    let d = model.insert(text("3"))?;
    Ok((Document::new(model)?, [first, second], [a, b, c, d]))
}

#[test]
fn timer_and_whole_slide_moves_preserve_source_locations() -> Result<(), ModelError> {
    let (doc, [first, second], [a, b, c, d]) = deck()?;
    let start = doc.snapshot()?;
    let timer = SlideSettings {
        score: None,
        timer: settings(1).timer,
    };
    let configured = doc.edit(start.version(), |tx| {
        tx.set_slide_settings(first, timer.clone())
    })?;
    assert_eq!(configured.model().slide_settings(first)?, &timer);
    assert_eq!(configured.model().order(), &[a, b, c, d]);
    let moved = doc.edit(configured.version(), |tx| tx.move_slide(first, 1))?;
    assert_eq!(moved.model().slides(), &[second, first]);
    assert_eq!(moved.model().order(), &[c, d, a, b]);
    assert_eq!(moved.model().slide_settings(first)?, &timer);
    assert_eq!(
        moved.model().slide_settings(second)?,
        &SlideSettings::default()
    );
    let restored = doc.undo(moved.version())?;
    assert_eq!(restored.model().slides(), &[first, second]);
    assert_eq!(restored.model().order(), &[a, b, c, d]);
    assert_eq!(restored.model().slide_settings(first)?, &timer);
    let original = doc.undo(restored.version())?;
    assert_eq!(
        original.model().slide_settings(first)?,
        &SlideSettings::default()
    );
    assert!(!doc.is_modified()?);
    for snapshot in [&configured, &moved, &restored, &original] {
        let model = snapshot.model();
        for (object, owner) in [(a, first), (b, first), (c, second), (d, second)] {
            assert_eq!(model.slide_of(object)?, Some(owner));
        }
        let mut issues = model.diagnostics();
        let issue = issues.next().unwrap();
        assert_eq!(issue.kind, DiagnosticKind::UnsupportedObject);
        assert_eq!(issue.location, source());
        assert_eq!(issue.source_slide, Some(first));
        assert_eq!(issues.next(), None);
        model.check_save()?;
    }
    Ok(())
}

#[test]
fn deleting_the_owner_removes_its_source_diagnostic_until_undo() -> Result<(), ModelError> {
    let (doc, [first, second], _) = deck()?;
    let initial = doc.snapshot()?;
    let deleted = doc.edit(initial.version(), |tx| tx.remove_slide(first))?;
    assert_eq!(deleted.model().slides(), &[second]);
    assert_eq!(deleted.model().diagnostics().count(), 0);
    let restored = doc.undo(deleted.version())?;
    assert!(
        restored
            .model()
            .diagnostics()
            .eq(initial.model().diagnostics())
    );
    let other = doc.edit(restored.version(), |tx| tx.remove_slide(second))?;
    assert!(
        other
            .model()
            .diagnostics()
            .eq(initial.model().diagnostics())
    );
    Ok(())
}

#[test]
fn moving_a_slide_cannot_mask_changes_to_its_objects() -> Result<(), ModelError> {
    let (doc, [first, second], [a, b, c, d]) = deck()?;
    let start = doc.snapshot()?;
    for result in [
        doc.edit(start.version(), |tx| {
            assert_eq!(tx.move_slide(first, 1), Ok(()));
            tx.move_to(a, 3)?;
            assert_eq!(tx.model().order(), &[c, d, b, a]);
            Ok(())
        }),
        doc.edit(start.version(), |tx| {
            assert_eq!(tx.move_slide(first, 1), Ok(()));
            tx.insert(text("4"))?;
            Ok(())
        }),
        doc.edit(start.version(), |tx| {
            assert_eq!(tx.move_slide(first, 1), Ok(()));
            tx.remove(a)?;
            Ok(())
        }),
    ] {
        assert_eq!(
            result.err(),
            Some(ModelError::Restricted {
                object: None,
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            })
        );
    }
    let live = doc.snapshot()?;
    assert_eq!(live.version(), start.version());
    assert_eq!(live.model().slides(), &[first, second]);
    assert_eq!(live.model().order(), &[a, b, c, d]);
    assert_eq!(
        doc.undo(live.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert!(!doc.is_modified()?);
    Ok(())
}
