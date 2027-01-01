//! What PowerPoint itself writes for each preset, frozen in `powerpoint.tsv`.
use super::*;
use eoc_model::DiagnosticKind;

const ANSWERS: &str = include_str!("powerpoint.tsv");

fn effect(name: &str) -> Effect {
    Effect::PRESETS
        .into_iter()
        .find(|effect| format!("{effect:?}") == name)
        .unwrap()
}

fn direction(name: &str) -> Option<Direction> {
    use Direction::*;
    [Left, Right, Up, Down, UpLeft, UpRight, DownLeft, DownRight]
        .into_iter()
        .find(|direction| format!("{direction:?}") == name)
}

/// The behaviors of an effect in the notation of the answers, without its visibility changes.
fn behaviors(time: Node<'_, '_>, p: &str) -> String {
    let value = |node: Node<'_, '_>, name: &str| {
        let numbers = "fltVal";
        let texts = node
            .descendants()
            .filter(|n| n.has_tag_name((p, name)) || n.has_tag_name((p, numbers)));
        texts
            .map(|n| n.attribute("val").unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    for node in time
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(p))
    {
        match node.tag_name().name() {
            "animEffect" => found.push(format!(
                "{}:{}",
                node.attribute("transition").unwrap(),
                node.attribute("filter").unwrap()
            )),
            "animScale" => {
                let by = node.children().find(|n| n.has_tag_name((p, "by"))).unwrap();
                found.push(format!("by {}", by.attribute("x").unwrap()));
            }
            "anim" => {
                let common = node
                    .children()
                    .find(|n| n.has_tag_name((p, "cBhvr")))
                    .unwrap();
                let base = common
                    .attribute("additive")
                    .map_or(String::new(), |v| format!("{v} "));
                let name = node
                    .descendants()
                    .find(|n| n.has_tag_name((p, "attrName")))
                    .and_then(|n| n.text())
                    .unwrap();
                found.push(format!(
                    "{base}{name} {}",
                    value(node, "strVal").join(" > ")
                ));
            }
            _ => {}
        }
    }
    found.join("; ")
}

#[test]
fn presets_use_the_numbers_sides_and_formulas_of_powerpoint() -> Result<()> {
    let rows: Vec<Vec<&str>> = ANSWERS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 25);
    let make = |_, shape| {
        let item = |row: &Vec<&str>| EffectNode {
            direction: direction(row[1]),
            ..EffectNode::new(shape, effect(row[0]))
        };
        rows.iter().map(item).collect()
    };
    let parts = sample(FileFormat::Pptx(Conformance::Transitional), make)?;
    let p = Conformance::Transitional.presentation();
    let doc = parse(parts.text(PATH)?)?;
    let times: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name((p, "cTn")) && n.has_attribute("presetClass"))
        .collect();
    assert_eq!(times.len(), rows.len());
    for (time, row) in times.into_iter().zip(&rows) {
        let key = |name| time.attribute(name).unwrap_or("0");
        assert_eq!(
            [key("presetClass"), key("presetID"), key("presetSubtype")],
            row[2..5],
            "{row:?}"
        );
        assert_eq!(behaviors(time, p), row[5], "{row:?}");
    }
    Ok(())
}

/// Blink hides the object for the first half of each run and spans the whole duration.
#[test]
fn a_blink_lasts_as_long_as_its_effect() -> Result<()> {
    for class in CLASSES {
        let parts = sample(FileFormat::Pptx(class), |_, shape| {
            vec![EffectNode::new(shape, Effect::Blink)]
        })?;
        let p = class.presentation();
        let doc = parse(parts.text(PATH)?)?;
        let blink = doc
            .descendants()
            .find(|n| n.has_tag_name((p, "anim")))
            .unwrap();
        assert_eq!(blink.attribute("calcmode"), Some("discrete"));
        let time = blink
            .descendants()
            .find(|n| n.has_tag_name((p, "cTn")))
            .unwrap();
        assert_eq!(time.attribute("dur"), Some("500"));
        let steps: Vec<_> = blink
            .descendants()
            .filter(|n| n.has_tag_name((p, "tav")))
            .map(|n| n.attribute("tm").unwrap().to_owned())
            .collect();
        assert_eq!(steps, [measure(class, 0), measure(class, 50_000)]);
    }
    Ok(())
}

/// The Float of PowerPoint 2003 turns and swings, and the zooms by four are other effects.
/// They play by what their behaviors say.
#[test]
fn older_floats_and_other_zooms_are_not_mistaken_for_the_presets() -> Result<()> {
    for class in CLASSES {
        let kind = FileFormat::Pptx(class);
        let make =
            |effect: Effect| sample(kind, move |_, shape| vec![EffectNode::new(shape, effect)]);
        for (effect, from, to) in [
            (Effect::FloatIn, r#"presetID="42""#, r#"presetID="30""#),
            (
                Effect::ZoomIn,
                r#"presetSubtype="16""#,
                r#"presetSubtype="32""#,
            ),
            (
                Effect::ZoomOut,
                r#"presetSubtype="32""#,
                r#"presetSubtype="16""#,
            ),
        ] {
            let mut parts = make(effect.clone())?;
            let source = parts.text(PATH)?;
            assert_eq!(source.matches(from).count(), 1);
            let changed = source.replace(from, to);
            parts.set(PATH, changed)?;
            let (_, doc) = Package::open(&parts.encode()?)?;
            let state = doc.snapshot()?;
            let model = state.model();
            let items = model.slide_animations(model.slides()[0])?;
            assert_eq!(items.len(), 1, "{effect:?}");
            assert!(matches!(items[0].effect, Effect::Custom(_)), "{effect:?}");
            let reported = model
                .diagnostics()
                .filter(|d| d.kind != DiagnosticKind::MissingFont)
                .count();
            assert_eq!(reported, 0, "{effect:?}");
        }
    }
    Ok(())
}
