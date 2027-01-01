//! Behaviors as PowerPoint 16.0.20625 writes them for its own presets.
use super::*;
use crate::{FileFormat, Package};
use eoc_model::{Behavior, BehaviorChange as Change, EffectClass};

const SHOW: &str = r#"<p:set><p:cBhvr><p:cTn id="6" dur="1" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn>TARGET<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set>"#;
const RISE: &str = r##"<p:animEffect transition="in" filter="fade"><p:cBhvr><p:cTn id="7" dur="1000"/>TARGET</p:cBhvr></p:animEffect><p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="8" dur="1000" fill="hold"/>TARGET<p:attrNameLst><p:attrName>ppt_x</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="#ppt_x"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_x"/></p:val></p:tav></p:tavLst></p:anim><p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="9" dur="900" decel="100000" fill="hold"/>TARGET<p:attrNameLst><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="#ppt_y+1"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_y-.03"/></p:val></p:tav></p:tavLst></p:anim><p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="10" dur="100" accel="100000" fill="hold"><p:stCondLst><p:cond delay="900"/></p:stCondLst></p:cTn>TARGET<p:attrNameLst><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="#ppt_y-.03"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_y"/></p:val></p:tav></p:tavLst></p:anim>"##;
const BOUNCE: &str = r##"<p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="7" dur="664" tmFilter="0.0,0.0; 0.25,0.07; 0.50,0.2; 0.75,0.467; 1.0,1.0"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn>TARGET<p:attrNameLst><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0" fmla="#ppt_y-sin(pi*$)/3"><p:val><p:fltVal val="0.5"/></p:val></p:tav><p:tav tm="100000"><p:val><p:fltVal val="1"/></p:val></p:tav></p:tavLst></p:anim><p:animScale><p:cBhvr><p:cTn id="8" dur="26"><p:stCondLst><p:cond delay="650"/></p:stCondLst></p:cTn>TARGET</p:cBhvr><p:to x="100000" y="60000"/></p:animScale><p:animScale><p:cBhvr><p:cTn id="9" dur="166" decel="50000"><p:stCondLst><p:cond delay="676"/></p:stCondLst></p:cTn>TARGET</p:cBhvr><p:to x="100000" y="100000"/></p:animScale>"##;
const GROW: &str = r#"<p:animScale><p:cBhvr><p:cTn id="6" dur="2000" fill="hold"/>TARGET</p:cBhvr><p:by x="150000" y="150000"/><p:to x="200000" y="200000"/></p:animScale>"#;
const SPIN: &str = r#"<p:animRot by="21600000"><p:cBhvr><p:cTn id="6" dur="2000" fill="hold"/>TARGET<p:attrNameLst><p:attrName>r</p:attrName></p:attrNameLst></p:cBhvr></p:animRot>"#;
const COLOR: &str = r#"<p:animClr clrSpc="rgb" dir="cw"><p:cBhvr><p:cTn id="6" dur="2000" fill="hold"/>TARGET<p:attrNameLst><p:attrName>fillcolor</p:attrName></p:attrNameLst></p:cBhvr><p:to><a:srgbClr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" val="FF0000"/></p:to></p:animClr>"#;

/// Puts one effect with these behaviors on the first object of a page.
fn deck(head: &str, behaviors: &str) -> Result<(Parts, String)> {
    let mut parts = sample(FileFormat::Pptx(Conformance::Transitional), |text, _| {
        vec![EffectNode::new(text, Effect::Disappear)]
    })?;
    let source = parts.text(PATH)?.to_owned();
    let xml = parse(&source)?;
    let p = Conformance::Transitional.presentation();
    let old = xml
        .descendants()
        .find(|n| n.has_tag_name((p, "cTn")) && n.has_attribute("presetClass"))
        .and_then(|n| n.parent_element())
        .ok_or(Error::InvalidXml)?;
    let shape = old
        .descendants()
        .find_map(|n| n.attribute("spid"))
        .ok_or(Error::InvalidXml)?;
    let target = format!(r#"<p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl>"#);
    let body = behaviors.replace("TARGET", &target);
    let node = format!(
        r#"<p:par><p:cTn id="50" {head} fill="hold" grpId="0" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst>{body}</p:childTnLst></p:cTn></p:par>"#
    );
    let mut edits = Edits::default();
    edits.replace(old.range(), node.clone());
    parts.set(PATH, edits.apply(&source)?)?;
    Ok((parts, node))
}

#[test]
fn powerpoint_presets_without_a_name_here_are_read_kept_and_rewritten_whole() -> Result<()> {
    let entrance = |body: &str| SHOW.to_owned() + body;
    for (head, body, class, count, length) in [
        (
            r#"presetID="37" presetClass="entr" presetSubtype="0""#,
            entrance(RISE),
            EffectClass::Entrance,
            5,
            1000,
        ),
        (
            r#"presetID="26" presetClass="entr" presetSubtype="0""#,
            entrance(BOUNCE),
            EffectClass::Entrance,
            4,
            842,
        ),
        (
            r#"presetID="6" presetClass="emph" presetSubtype="0""#,
            GROW.to_owned(),
            EffectClass::Emphasis,
            1,
            2000,
        ),
        (
            r#"presetID="8" presetClass="emph" presetSubtype="0""#,
            SPIN.to_owned(),
            EffectClass::Emphasis,
            1,
            2000,
        ),
    ] {
        let (parts, node) = deck(head, &body)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let page = model.slides()[0];
        let [item] = model.slide_animations(page)? else {
            panic!("{head}")
        };
        let Effect::Custom(effect) = &item.effect else {
            panic!("{head} {:?}", item.effect)
        };
        assert_eq!((effect.class, effect.behaviors.len()), (class, count));
        assert_eq!(item.duration_ms, length, "{head}");
        assert!(
            Parts::read(&pkg.encode(&state)?)?
                .text(PATH)?
                .contains(&node)
        );
        let expected = EffectNode {
            delay_ms: 400,
            ..item.clone()
        };
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 0, expected.clone())
        })?;
        let saved = Package::open(&pkg.encode(&edited)?)?.1.snapshot()?;
        let found = saved.model().slide_animations(saved.model().slides()[0])?;
        assert_eq!(found.len(), 1);
        assert_eq!(
            (&found[0].effect, found[0].delay_ms),
            (&expected.effect, 400),
            "{head}"
        );
    }
    Ok(())
}

#[test]
fn a_resized_grow_reads_its_end_and_not_the_ignored_distance() -> Result<()> {
    let head = r#"presetID="6" presetClass="emph" presetSubtype="0""#;
    let (parts, _) = deck(head, GROW)?;
    let state = Package::open(&parts.encode()?)?.1.snapshot()?;
    let model = state.model();
    let Effect::Custom(effect) = &model.slide_animations(model.slides()[0])?[0].effect else {
        panic!()
    };
    let scale = Change::Scale {
        from: None,
        to: Some([200_000, 200_000]),
        by: None,
    };
    assert_eq!(effect.behaviors, [Behavior::new(scale, 2000)]);
    let usual = GROW.replace(r#"<p:to x="200000" y="200000"/>"#, "");
    let (parts, _) = deck(head, &usual)?;
    let state = Package::open(&parts.encode()?)?.1.snapshot()?;
    let model = state.model();
    assert_eq!(
        model.slide_animations(model.slides()[0])?[0].effect,
        Effect::GrowShrink
    );
    Ok(())
}

#[test]
fn speed_changes_every_time_inside_and_a_container_hands_its_laps_to_its_only_effect() -> Result<()>
{
    let only = |parts: &Parts| -> Result<EffectNode> {
        let state = Package::open(&parts.encode()?)?.1.snapshot()?;
        let model = state.model();
        match model.slide_animations(model.slides()[0])? {
            [item] => Ok(item.clone()),
            other => panic!("{other:?}"),
        }
    };
    let head = r#"presetID="26" presetClass="entr" presetSubtype="0" spd="200000""#;
    let (parts, _) = deck(head, &(SHOW.replace("dur=\"1\"", "dur=\"2\"") + BOUNCE))?;
    let item = only(&parts)?;
    let Effect::Custom(effect) = &item.effect else {
        panic!()
    };
    let times = effect.behaviors.iter().map(|b| (b.delay_ms, b.duration_ms));
    assert_eq!(
        times.collect::<Vec<_>>(),
        [
            (0, Some(1)),
            (0, Some(332)),
            (325, Some(13)),
            (338, Some(83))
        ]
    );
    assert_eq!(item.duration_ms, 421);

    let spin = r#"presetID="8" presetClass="emph" presetSubtype="0""#;
    let (mut parts, node) = deck(spin, SPIN)?;
    let source = parts.text(PATH)?.to_owned();
    let at = source.find(&node).ok_or(Error::InvalidXml)?;
    let holder = source[..at].rfind("<p:cTn ").ok_or(Error::InvalidXml)? + "<p:cTn ".len();
    let mut lapped = source.clone();
    lapped.insert_str(holder, r#"repeatCount="3000" autoRev="1" "#);
    parts.set(PATH, lapped.clone())?;
    let item = only(&parts)?;
    assert_eq!((item.repeat, item.auto_reverse), (Some(3.), true));
    assert_eq!(item.active_ms(), Some(12_000));
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    assert_eq!(Parts::read(&pkg.encode(&state)?)?.text(PATH)?, lapped);
    let page = state.model().slides()[0];
    let edited = doc.edit(state.version(), |tx| {
        let mut later = tx.model().slide_animations(page)?[0].clone();
        later.delay_ms = 250;
        tx.replace_animation(page, 0, later)
    })?;
    let saved = Parts::read(&pkg.encode(&edited)?)?;
    let after = only(&saved)?;
    assert_eq!(
        (after.repeat, after.auto_reverse, after.delay_ms),
        (Some(3.), true, 250)
    );
    Ok(())
}

const FILTERS: [&str; 33] = [
    "wipe(up)",
    "wipe(right)",
    "wipe(down)",
    "wipe(left)",
    "barn(inVertical)",
    "barn(inHorizontal)",
    "barn(outVertical)",
    "barn(outHorizontal)",
    "blinds(horizontal)",
    "blinds(vertical)",
    "box(in)",
    "box(out)",
    "checkerboard(across)",
    "checkerboard(down)",
    "circle(in)",
    "circle(out)",
    "diamond(in)",
    "diamond(out)",
    "dissolve",
    "plus(in)",
    "plus(out)",
    "randombar(horizontal)",
    "randombar(vertical)",
    "strips(downLeft)",
    "strips(downRight)",
    "strips(upLeft)",
    "strips(upRight)",
    "wedge",
    "wheel(1)",
    "wheel(2)",
    "wheel(3)",
    "wheel(4)",
    "wheel(8)",
];

/// The only effect of a deck, and the same effect after an edit made EOC write it anew.
fn rewritten(parts: &Parts) -> Result<[EffectNode; 2]> {
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let model = state.model();
    let page = model.slides()[0];
    let [item] = model.slide_animations(page)? else {
        return Err(Error::Unrepresentable);
    };
    let later = EffectNode {
        delay_ms: 400,
        ..item.clone()
    };
    let edited = doc.edit(state.version(), |tx| tx.replace_animation(page, 0, later))?;
    let saved = Package::open(&pkg.encode(&edited)?)?.1.snapshot()?;
    let model = saved.model();
    let [again] = model.slide_animations(model.slides()[0])? else {
        return Err(Error::Unrepresentable);
    };
    assert_eq!(again.delay_ms, 400);
    Ok([item.clone(), again.clone()])
}

fn changes(item: &EffectNode) -> Vec<Behavior> {
    match &item.effect {
        Effect::Custom(effect) => effect.behaviors.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_filter_of_powerpoint_is_read_and_written_under_its_own_name() -> Result<()> {
    let mut seen = Vec::new();
    for (index, filter) in FILTERS.into_iter().enumerate() {
        let body = SHOW.to_owned()
            + &format!(
                r#"<p:animEffect transition="in" filter="{filter}"><p:cBhvr><p:cTn id="7" dur="500"/>TARGET</p:cBhvr></p:animEffect>"#
            );
        let head = format!(
            r#"presetID="{}" presetClass="entr" presetSubtype="0""#,
            100 + index
        );
        let (parts, _) = deck(&head, &body)?;
        let [read, again] = rewritten(&parts)?;
        assert_eq!(read.effect, again.effect, "{filter}");
        let change = changes(&read)[1].change.clone();
        assert!(matches!(change, Change::Reveal { entering: true, .. }));
        assert!(!seen.contains(&change), "{filter}");
        seen.push(change);
    }
    Ok(())
}

/// The Transparency of PowerPoint 16.0.20625 has a second behavior that only browsers read.
#[test]
fn a_transparency_plays_its_opacity_and_keeps_the_filter_for_browsers() -> Result<()> {
    let body = r#"<p:set><p:cBhvr><p:cTn id="6" dur="indefinite"/>TARGET<p:attrNameLst><p:attrName>style.opacity</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="0.5"/></p:to></p:set><p:animEffect filter="image" prLst="opacity: 0.5"><p:cBhvr rctx="IE"><p:cTn id="7" dur="indefinite"/>TARGET</p:cBhvr></p:animEffect>"#;
    let head = r#"presetID="9" presetClass="emph" presetSubtype="0""#;
    let (parts, _) = deck(head, body)?;
    let [read, again] = rewritten(&parts)?;
    assert_eq!(read.effect, again.effect);
    assert_eq!(changes(&read)[1].change, Change::Browser);
    assert_eq!(changes(&again)[1].settings.as_deref(), Some("opacity: 0.5"));
    assert_eq!(changes(&again)[1].context.as_deref(), Some("IE"));
    Ok(())
}

/// Flash Once and Light Speed as an exit, as PowerPoint 16.0.20625 writes them.
#[test]
fn flashes_shears_and_requests_to_accumulate_survive_a_rewrite() -> Result<()> {
    let hide = SHOW
        .replace(r#"val="visible""#, r#"val="hidden""#)
        .replace(r#"delay="0""#, r#"delay="999""#);
    let flash = r#"<p:anim calcmode="discrete" valueType="str"><p:cBhvr><p:cTn id="7" dur="1000"/>TARGET<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="hidden"/></p:val></p:tav><p:tav tm="50000"><p:val><p:strVal val="visible"/></p:val></p:tav></p:tavLst></p:anim>"#;
    let head = r#"presetID="11" presetClass="exit" presetSubtype="0""#;
    let (parts, _) = deck(head, &(flash.to_owned() + &hide))?;
    let [read, again] = rewritten(&parts)?;
    assert_eq!(read.effect, again.effect);
    assert_eq!(
        changes(&read)[0].change,
        Change::Flash(vec![(0, false), (50_000, true)])
    );

    let lean = r#"<p:anim from="0" to="-1.0" calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="7" dur="200" accel="50000"/>TARGET<p:attrNameLst><p:attrName>xshear</p:attrName></p:attrNameLst></p:cBhvr></p:anim><p:set><p:cBhvr><p:cTn id="8" dur="800"/>TARGET<p:attrNameLst><p:attrName>xshear</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="-1.0"/></p:to></p:set>"#;
    let head = r#"presetID="34" presetClass="exit" presetSubtype="0""#;
    let (parts, _) = deck(head, &(lean.to_owned() + &hide))?;
    let [read, again] = rewritten(&parts)?;
    assert_eq!(read.effect, again.effect);
    assert_eq!(changes(&read).len(), 3);

    let head = r#"presetID="8" presetClass="emph" presetSubtype="0" repeatCount="3000""#;
    let sum = SPIN.replace("<p:cBhvr>", r#"<p:cBhvr accumulate="always">"#);
    let [read, again] = rewritten(&deck(head, &sum)?.0)?;
    assert_eq!((&read.effect, read.repeat), (&again.effect, again.repeat));
    assert!(changes(&read)[0].accumulates && read.repeat == Some(3.));
    Ok(())
}

#[test]
fn what_cannot_be_played_as_written_stays_in_the_file_and_is_reported() -> Result<()> {
    let spin = r#"presetID="8" presetClass="emph" presetSubtype="0""#;
    for (head, body) in [
        (
            r#"presetID="1" presetClass="emph" presetSubtype="2""#.to_owned(),
            COLOR.to_owned(),
        ),
        (
            r#"presetID="9" presetClass="entr" presetSubtype="0""#.to_owned(),
            SHOW.to_owned() + &RISE.replace("\"fade\"", "\"pixelate\""),
        ),
        (
            r#"presetID="37" presetClass="entr" presetSubtype="0""#.to_owned(),
            RISE.replace("#ppt_y+1", "rand(1)"),
        ),
        (format!(r#"{spin} spd="30000""#), SPIN.to_owned()),
        (format!(r#"{spin} spd="-100000""#), SPIN.to_owned()),
    ] {
        let (parts, node) = deck(&head, &body)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert!(
            model.slide_animations(model.slides()[0])?.is_empty(),
            "{head}"
        );
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject)
        );
        assert!(
            Parts::read(&pkg.encode(&state)?)?
                .text(PATH)?
                .contains(&node),
            "{head}"
        );
    }
    Ok(())
}
