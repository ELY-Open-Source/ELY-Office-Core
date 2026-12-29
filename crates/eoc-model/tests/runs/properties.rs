use std::ops::Range;

use eoc_model::{Document, EditTarget, Model, ModelError, Object, ObjectId, TextFormat};

use super::face;

type Letter = (char, usize, Option<&'static str>);
type Edit<'a> = (Range<usize>, &'a str);
const SOURCE: [Range<usize>; 4] = [0..2, 2..5, 5..7, 7..8];

fn byte_at(letters: &[Letter], index: usize) -> usize {
    letters[..index].iter().map(|x| x.0.len_utf8()).sum()
}

fn check(
    model: &Model,
    id: ObjectId,
    letters: &[Letter],
    steps: &[&[Edit<'_>]],
) -> Result<(), ModelError> {
    let mut text = String::new();
    let mut formats = Vec::new();
    for group in letters.chunk_by(|a, b| a.2 == b.2) {
        let start = text.len();
        text.extend(group.iter().map(|x| x.0));
        if let Some(name) = group[0].2 {
            formats.push(TextFormat {
                bytes: start..text.len(),
                format: face(name),
            });
        }
    }
    let mut runs = Vec::new();
    let mut start = 0;
    for (source, original) in SOURCE.into_iter().enumerate() {
        let end = byte_at(letters, letters.partition_point(|x| x.1 <= source));
        runs.push((original, start..end));
        start = end;
    }
    assert_eq!(EditTarget::Object(id).text(model)?, text, "{steps:?}");
    assert_eq!(model.text_edits(id), Some(runs.as_slice()), "{steps:?}");
    assert_eq!(model.text_formats(id)?, formats, "{steps:?}");
    Ok(())
}

fn replay(steps: &[&[Edit<'_>]]) -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("01形345".into()))?;
    model.record_text_runs(id, &SOURCE)?;
    for (bytes, name) in [(0..1, "A"), (2..6, "B"), (6..7, "A")] {
        model.set_text_format(id, bytes, face(name))?;
    }
    let doc = Document::new(model)?;
    let mut current = doc.snapshot()?;
    let mut letters = vec![
        ('0', 0, Some("A")),
        ('1', 0, None),
        ('形', 1, Some("B")),
        ('3', 2, Some("B")),
        ('4', 2, Some("A")),
        ('5', 3, None),
    ];
    check(current.model(), id, &letters, steps)?;
    let mut history = vec![letters.clone()];
    for &step in steps {
        let edits: Vec<_> = step
            .iter()
            .map(|(r, s)| (byte_at(&letters, r.start)..byte_at(&letters, r.end), *s))
            .collect();
        // Apply right to left so every selection and its style refer to the pre-edit text.
        for (r, s) in step.iter().rev() {
            if letters[r.clone()].iter().map(|x| x.0).eq(s.chars()) {
                continue;
            }
            let at = if r.is_empty() {
                r.start.saturating_sub(1)
            } else {
                r.start
            };
            let (run, style) = letters.get(at).map_or((0, None), |x| (x.1, x.2));
            letters.splice(r.clone(), s.chars().map(|ch| (ch, run, style)));
        }
        current = doc.edit(current.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &edits)
        })?;
        check(current.model(), id, &letters, steps)?;
        let unchanged = history.last() == Some(&letters);
        assert_eq!(current.changes().is_empty(), unchanged, "{steps:?}");
        if !unchanged {
            history.push(letters.clone());
        }
    }
    for expected in history.iter().rev().skip(1) {
        current = doc.undo(current.version())?;
        check(current.model(), id, expected, steps)?;
    }
    assert!(!doc.can_undo(current.version())?);
    for expected in history.iter().skip(1) {
        current = doc.redo(current.version())?;
        check(current.model(), id, expected, steps)?;
    }
    assert!(!doc.can_redo(current.version())?);
    Ok(())
}

#[test]
fn adjacent_and_overlapping_rounds_follow_character_origins() -> Result<(), ModelError> {
    for start in 0..6 {
        for end in start + 1..=6 {
            for replacement in ["", "形7"] {
                let at = start + replacement.chars().count();
                replay(&[
                    &[(start..end, replacement), (end..end, "2")],
                    &[(at.saturating_sub(1)..at + 1, "初"), (at + 1..at + 1, "4")],
                ])?;
            }
        }
    }
    replay(&[&[(1..4, "")], &[(0..2, "04"), (3..3, "形")]])?;
    replay(&[
        &[(0..6, "01形345")],
        &[(0..1, ""), (1..2, "01")],
        &[(0..2, "0"), (2..3, "1形")],
        &[(0..3, "")],
        &[(0..0, "初")],
        &[(0..4, "")],
        &[(0..0, "形7")],
    ])
}
