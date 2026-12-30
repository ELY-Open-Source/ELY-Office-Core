use std::num::NonZeroU32;

use eoc_model::{Format, Model, ModelError, Style, StyleId};

fn child(parent: StyleId) -> Style {
    Style {
        parent: Some(parent),
        format: Format::default(),
    }
}

#[test]
fn nearest_declared_property_wins_including_explicit_false() -> Result<(), ModelError> {
    let mut model = Model::default();
    let root = model.insert_style(Style {
        parent: None,
        format: Format {
            bold: Some(true),
            italic: Some(true),
            font_family: Some("Calibri".into()),
            font_size_hundredths_pt: NonZeroU32::new(1050),
            color_rgb: Some([23, 45, 78]),
            ..Default::default()
        },
    })?;
    let middle = model.insert_style(Style {
        parent: Some(root),
        format: Format {
            bold: Some(false),
            font_family: Some("Cambria".into()),
            ..Format::default()
        },
    })?;
    let declaration = Style {
        parent: Some(middle),
        format: Format {
            italic: Some(false),
            color_rgb: Some([0, 0, 0]),
            ..Format::default()
        },
    };
    let leaf = model.insert_style(declaration.clone())?;
    let mut expected = Format {
        bold: Some(false),
        italic: Some(false),
        font_family: Some("Cambria".into()),
        font_size_hundredths_pt: NonZeroU32::new(1050),
        color_rgb: Some([0, 0, 0]),
        ..Default::default()
    };
    assert_eq!(model.resolve_style(leaf)?, expected);
    let mut changed = model.style(root)?.clone();
    changed.format.font_size_hundredths_pt = NonZeroU32::new(1200);
    model.update_style(root, changed)?;
    expected.font_size_hundredths_pt = NonZeroU32::new(1200);
    assert_eq!(model.resolve_style(leaf)?, expected);
    assert_eq!(model.style(leaf)?, &declaration);
    Ok(())
}

#[test]
fn cycle_rejection_preserves_declarations_and_inherited_format() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut original = Style::default();
    original.format.bold = Some(true);
    let root = model.insert_style(original.clone())?;
    let middle = model.insert_style(child(root))?;
    let leaf = model.insert_style(child(middle))?;
    for proposed_parent in [root, leaf] {
        assert_eq!(
            model.update_style(root, child(proposed_parent)),
            Err(ModelError::StyleCycle(root))
        );
        assert_eq!(model.style(root)?, &original);
        assert_eq!(model.style(middle)?, &child(root));
        assert_eq!(model.style(leaf)?, &child(middle));
        assert_eq!(model.resolve_style(leaf)?, original.format);
    }
    Ok(())
}

#[test]
fn deleted_ids_cannot_be_read_or_reintroduced_as_parents() -> Result<(), ModelError> {
    let mut model = Model::default();
    let removed = model.insert_style(Style::default())?;
    model.remove_style(removed)?;
    let root = model.insert_style(Style::default())?;
    let leaf = model.insert_style(child(root))?;
    assert_ne!(root, removed);
    assert_eq!(model.style(removed), Err(ModelError::MissingStyle(removed)));
    assert_eq!(
        model.resolve_style(removed),
        Err(ModelError::MissingStyle(removed))
    );
    assert_eq!(
        model.remove_style(removed),
        Err(ModelError::MissingStyle(removed))
    );
    assert_eq!(
        model.update_style(removed, child(root)),
        Err(ModelError::MissingStyle(removed))
    );
    assert_eq!(
        model.insert_style(child(removed)),
        Err(ModelError::MissingStyle(removed))
    );
    assert_eq!(
        model.update_style(leaf, child(removed)),
        Err(ModelError::MissingStyle(removed))
    );
    assert_eq!(model.style(leaf)?, &child(root));
    assert_eq!(model.resolve_style(leaf)?, Format::default());
    Ok(())
}

#[test]
fn removing_a_parent_requires_detaching_every_child() -> Result<(), ModelError> {
    let mut model = Model::default();
    let root = model.insert_style(Style::default())?;
    let first = model.insert_style(child(root))?;
    let second = model.insert_style(child(root))?;
    model.update_style(second, child(first))?;
    assert_eq!(model.remove_style(root), Err(ModelError::StyleInUse(root)));
    assert_eq!(model.style(root)?, &Style::default());
    assert_eq!(model.style(first)?, &child(root));
    let mut detached = Style::default();
    detached.format.italic = Some(false);
    model.update_style(first, detached.clone())?;
    model.remove_style(root)?;
    assert_eq!(model.resolve_style(second)?, detached.format);
    model.remove_style(second)?;
    model.remove_style(first)?;
    Ok(())
}

#[test]
fn deep_inheritance_resolves_and_rejects_a_back_edge() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut original = Style::default();
    original.format.color_rgb = Some([9, 17, 25]);
    let root = model.insert_style(original.clone())?;
    let mut leaf = root;
    for _ in 0..4096 {
        leaf = model.insert_style(child(leaf))?;
    }
    assert_eq!(
        model.update_style(root, child(leaf)),
        Err(ModelError::StyleCycle(root))
    );
    assert_eq!(model.resolve_style(leaf)?, original.format);
    Ok(())
}
