use super::*;
use crate::OdfVersion::*;
use eoc_model::{Document, Snapshot};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Pptx(Conformance::Strict),
    FileFormat::Pptx(Conformance::Transitional),
    FileFormat::Odp(V1_2),
    FileFormat::Odp(V1_3),
    FileFormat::Odp(V1_4),
    FileFormat::Odp(V1_4Extended),
];

fn source(format: FileFormat, parts: &Parts) -> Result<&str> {
    parts.text(if matches!(format, FileFormat::Pptx(_)) {
        PATH
    } else {
        "content.xml"
    })
}

fn effects(snapshot: &Snapshot) -> Result<Vec<EffectNode>> {
    let model = snapshot.model();
    Ok(model.slide_animations(model.slides()[0])?.to_vec())
}

fn open(parts: &Parts) -> Result<(Package, Document, Snapshot)> {
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    Ok((package, doc, state))
}

/// Effects of a saved copy, bound to the objects of the snapshot it came from.
fn reread(parts: &Parts, original: &Snapshot) -> Result<Vec<EffectNode>> {
    let (_, _, copy) = open(parts)?;
    let ids = copy.model().order().iter().copied();
    let ids = ids.zip(original.model().order().iter().copied()).collect();
    effects(&copy)?
        .iter()
        .map(|item| Ok(item.rebound(&ids)?))
        .collect()
}

/// Shape identifiers of the text box and the rectangle in an empty native page.
fn page(class: Conformance) -> Result<(Parts, [String; 2])> {
    let parts = sample(FileFormat::Pptx(class), |_, _| vec![])?;
    let xml = parse(parts.text(PATH)?)?;
    let p = class.presentation();
    let mut ids = Vec::new();
    for shape in xml.descendants().filter(|n| n.has_tag_name((p, "sp"))) {
        ids.push(
            art::property(shape, p)?
                .unwrap()
                .attribute("id")
                .unwrap()
                .to_owned(),
        );
    }
    drop(xml);
    Ok((parts, ids.try_into().unwrap()))
}

fn install(parts: &mut Parts, class: Conformance, body: &str, builds: &str) -> Result<String> {
    let p = class.presentation();
    let timing = format!(
        r#"<p:timing xmlns:p="{p}"><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>{body}</p:childTnLst></p:cTn></p:par></p:tnLst>{builds}</p:timing>"#
    );
    let source = parts.text(PATH)?;
    let text = source.replace("</p:sld>", &format!("{timing}</p:sld>"));
    assert_ne!(source, text);
    parts.set(PATH, text.clone())?;
    Ok(text)
}

fn main(steps: &str) -> String {
    format!(
        r#"<p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{steps}</p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq>"#
    )
}

fn par(id: u32, begin: &str, body: &str) -> String {
    format!(
        r#"<p:par><p:cTn id="{id}" fill="hold"><p:stCondLst>{begin}</p:stCondLst><p:childTnLst>{body}</p:childTnLst></p:cTn></p:par>"#
    )
}

fn at(ms: &str) -> String {
    format!(r#"<p:cond delay="{ms}"/>"#)
}

fn set(id: u32, shape: &str, delay: u32, value: &str) -> String {
    format!(
        r#"<p:set><p:cBhvr><p:cTn id="{id}" dur="1" fill="hold"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="{value}"/></p:to></p:set>"#
    )
}

fn fade(id: u32, shape: &str, mode: &str, ms: u32) -> String {
    format!(
        r#"<p:animEffect transition="{mode}" filter="fade"><p:cBhvr><p:cTn id="{id}" dur="{ms}"/><p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl></p:cBhvr></p:animEffect>"#
    )
}

fn entrance(id: u32, shape: &str, role: &str, delay: u32, ms: u32) -> String {
    format!(
        r#"<p:par><p:cTn id="{id}" presetID="10" presetClass="entr" presetSubtype="0" fill="hold" nodeType="{role}"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst>{}{}</p:childTnLst></p:cTn></p:par>"#,
        set(id + 1, shape, 0, "visible"),
        fade(id + 2, shape, "in", ms)
    )
}

fn check_tree(source: &str, class: Conformance) -> Result<()> {
    let xml = parse(source)?;
    let p = class.presentation();
    let times = || xml.descendants().filter(|n| n.has_tag_name((p, "cTn")));
    let mut ids = BTreeSet::new();
    assert!(times().all(|n| ids.insert(n.attribute("id").unwrap())));
    let links = xml.descendants().filter(|n| n.has_tag_name((p, "tn")));
    assert!(
        links
            .into_iter()
            .all(|n| ids.contains(n.attribute("val").unwrap()))
    );
    let main = times()
        .filter(|n| n.attribute("nodeType") == Some("mainSeq"))
        .collect::<Vec<_>>();
    assert!(main.len() <= 1);
    for list in xml
        .descendants()
        .filter(|n| n.has_tag_name((p, "childTnLst")))
    {
        assert!(list.children().any(|n| n.is_element()));
    }
    for effect in times().filter(|n| n.has_attribute("presetClass")) {
        let depth = effect
            .ancestors()
            .skip(1)
            .filter(|n| n.has_tag_name((p, "cTn")))
            .take_while(|n| !n.has_attribute("nodeType"))
            .count();
        assert_eq!(depth, 2);
    }
    Ok(())
}

#[test]
fn a_native_tree_keeps_blocks_entry_steps_end_conditions_and_after_effects() -> Result<()> {
    for class in CLASSES {
        let (mut parts, [text, shape]) = page(class)?;
        let grow = measure(class, 150_000);
        let exit = format!(
            r#"<p:par><p:cTn id="9" presetID="10" presetClass="exit" presetSubtype="0" fill="hold" nodeType="afterEffect"><p:stCondLst><p:cond delay="250"/></p:stCondLst><p:childTnLst>{}{}</p:childTnLst></p:cTn></p:par>"#,
            fade(10, &shape, "out", 400),
            set(11, &shape, 399, "hidden")
        );
        let entry = par(
            3,
            r#"<p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond>"#,
            &(par(4, &at("0"), &entrance(5, &text, "afterEffect", 0, 500))
                + &par(8, &at("500"), &exit)),
        );
        let emphasis = format!(
            r#"<p:par><p:cTn id="22" presetID="6" presetClass="emph" presetSubtype="0" repeatCount="indefinite" fill="hold" grpId="0" nodeType="clickEffect"><p:stCondLst><p:cond delay="500"/></p:stCondLst><p:endCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:endCondLst><p:childTnLst><p:animScale><p:cBhvr><p:cTn id="23" dur="1000" fill="hold"/><p:tgtEl><p:spTgt spid="{text}"/></p:tgtEl></p:cBhvr><p:by x="{grow}" y="{grow}"/></p:animScale></p:childTnLst></p:cTn></p:par>"#
        );
        let brief = format!(
            r#"<p:par><p:cTn id="24" presetID="1" presetClass="entr" presetSubtype="0" fill="hold" grpId="0" nodeType="withEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst>{}</p:childTnLst><p:subTnLst><p:set><p:cBhvr override="childStyle"><p:cTn id="26" dur="1" fill="hold" display="0" masterRel="nextClick" afterEffect="1"/><p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="hidden"/></p:to></p:set></p:subTnLst></p:cTn></p:par>"#,
            set(25, &shape, 0, "visible")
        );
        let click = par(
            20,
            &at("indefinite"),
            &(par(21, &at("0"), &(emphasis + &brief))
                + &par(
                    30,
                    &at("1500"),
                    &entrance(31, &shape, "afterEffect", 0, 300),
                )),
        );
        let button = format!(
            r#"<p:cond evt="onClick" delay="0"><p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl></p:cond>"#
        );
        let wipe = format!(
            r#"<p:par><p:cTn id="43" presetID="22" presetClass="entr" presetSubtype="1" repeatDur="1250" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst>{}<p:animEffect transition="in" filter="wipe(up)"><p:cBhvr><p:cTn id="45" dur="500"/><p:tgtEl><p:spTgt spid="{text}"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par>"#,
            set(44, &text, 0, "visible")
        );
        let branch = format!(
            r#"<p:seq concurrent="1" nextAc="seek"><p:cTn id="40" restart="whenNotActive" fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst>{button}</p:stCondLst><p:endSync evt="end" delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst>{}</p:childTnLst></p:cTn><p:nextCondLst>{button}</p:nextCondLst></p:seq>"#,
            par(41, &at("0"), &par(42, &at("0"), &wipe))
        );
        let builds =
            format!(r#"<p:bldLst><p:bldP spid="{shape}" grpId="0" animBg="1"/></p:bldLst>"#);
        let original = install(
            &mut parts,
            class,
            &(main(&(entry + &click)) + &branch),
            &builds,
        )?;
        let (package, doc, state) = open(&parts)?;
        let &[text, shape] = state.model().order() else {
            panic!()
        };
        let node = |target, effect, start, delay_ms, duration_ms| EffectNode {
            start,
            delay_ms,
            duration_ms,
            ..EffectNode::new(target, effect)
        };
        let mut expected = vec![
            node(text, Effect::FadeIn, Start::AfterPrevious, 0, 500),
            node(shape, Effect::FadeOut, Start::AfterPrevious, 250, 400),
            node(text, Effect::GrowShrink, Start::Click, 500, 1000),
            node(shape, Effect::Appear, Start::WithBlock, 0, 1),
            node(shape, Effect::FadeIn, Start::AfterPrevious, 1499, 300),
            node(text, Effect::WipeIn, Start::Object(shape), 0, 500),
        ];
        expected[2].repeat = None;
        expected[2].stop_on_click = true;
        expected[3].exit = End::HideOnClick;
        // PowerPoint calls wipe(up) "From Top", so its edge moves down.
        expected[5].direction = Some(Direction::Down);
        expected[5].repeat = None;
        expected[5].repeat_for_ms = Some(1250);
        assert_eq!(effects(&state)?, expected);
        assert_eq!(state.model().diagnostics().count(), 0);
        assert_eq!(Parts::read(&package.encode(&state)?)?.text(PATH)?, original);
        let page = state.model().slides()[0];
        expected[2].duration_ms = 750;
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 2, expected[2].clone())
        })?;
        let saved = Parts::read(&package.encode(&edited)?)?;
        let xml = saved.text(PATH)?;
        check_tree(xml, class)?;
        assert!(xml.contains(&branch) && xml.contains(r#"evt="onBegin""#));
        assert_eq!(reread(&saved, &state)?, expected);
        expected.remove(0);
        let shorter = doc.edit(edited.version(), |tx| {
            tx.remove_animation(page, 0).map(|_| ())
        })?;
        let saved = Parts::read(&package.encode(&shorter)?)?;
        check_tree(saved.text(PATH)?, class)?;
        assert_eq!(reread(&saved, &state)?, expected);
    }
    Ok(())
}

#[test]
fn serial_nodes_become_after_effects_and_unflattenable_containers_stay_untouched() -> Result<()> {
    for class in CLASSES {
        let (empty, [text, shape]) = page(class)?;
        let bytes = empty.encode()?;
        let pair =
            entrance(5, &text, "clickEffect", 0, 400) + &entrance(9, &shape, "withEffect", 50, 300);
        let serial = format!(
            r#"<p:seq><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="20"/></p:stCondLst><p:childTnLst>{pair}</p:childTnLst></p:cTn></p:seq>"#
        );
        let mut parts = Parts::read(&bytes)?;
        install(
            &mut parts,
            class,
            &main(&par(3, &at("indefinite"), &serial)),
            "",
        )?;
        let (_, _, state) = open(&parts)?;
        let found = effects(&state)?;
        assert_eq!(found.len(), 2);
        assert_eq!((&found[0].start, found[0].delay_ms), (&Start::Click, 20));
        assert_eq!(
            (&found[1].start, found[1].delay_ms),
            (&Start::AfterPrevious, 50)
        );

        let blocks = [
            format!(
                r#"<p:par><p:cTn id="4" fill="hold" repeatCount="2000"><p:childTnLst>{pair}</p:childTnLst></p:cTn></p:par>"#
            ),
            format!(
                r#"<p:par><p:cTn id="4" fill="hold" autoRev="1"><p:childTnLst>{pair}</p:childTnLst></p:cTn></p:par>"#
            ),
            format!(
                r#"<p:excl><p:cTn id="4" fill="hold"><p:childTnLst>{pair}</p:childTnLst></p:cTn></p:excl>"#
            ),
        ];
        for block in blocks {
            let step = par(3, &at("indefinite"), &block);
            let mut parts = Parts::read(&bytes)?;
            let original = install(&mut parts, class, &main(&step), "")?;
            let (package, doc, state) = open(&parts)?;
            let model = state.model();
            assert!(effects(&state)?.is_empty());
            assert_eq!(model.diagnostics().count(), 2);
            assert_eq!(Parts::read(&package.encode(&state)?)?.text(PATH)?, original);
            let page = model.slides()[0];
            let added = EffectNode::new(model.order()[1], Effect::ZoomOut);
            let edited = doc.edit(state.version(), |tx| {
                tx.insert_animation(page, 0, added.clone())
            })?;
            let saved = Parts::read(&package.encode(&edited)?)?;
            let xml = saved.text(PATH)?;
            assert!(xml.contains(&step));
            assert_eq!(xml.matches(r#"nodeType="mainSeq""#).count(), 1);
            assert_eq!(reread(&saved, &state)?, [added]);
        }
    }
    Ok(())
}

#[test]
fn a_different_scale_is_not_played_as_the_listed_preset() -> Result<()> {
    for class in CLASSES {
        let (mut parts, [text, _]) = page(class)?;
        let double = measure(class, 200_000);
        let grow = format!(
            r#"<p:par><p:cTn id="5" presetID="6" presetClass="emph" fill="hold" nodeType="clickEffect"><p:childTnLst><p:animScale><p:cBhvr><p:cTn id="6" dur="500"/><p:tgtEl><p:spTgt spid="{text}"/></p:tgtEl></p:cBhvr><p:by x="{double}" y="{double}"/></p:animScale></p:childTnLst></p:cTn></p:par>"#
        );
        let step = par(3, &at("indefinite"), &par(4, &at("0"), &grow));
        let original = install(&mut parts, class, &main(&step), "")?;
        let (package, _, state) = open(&parts)?;
        let found = effects(&state)?;
        let [item] = found.as_slice() else {
            panic!("{found:?}")
        };
        let Effect::Custom(effect) = &item.effect else {
            panic!("{item:?}")
        };
        let change = eoc_model::BehaviorChange::Scale {
            from: None,
            to: None,
            by: Some([200_000, 200_000]),
        };
        assert_eq!(effect.behaviors.len(), 1);
        assert_eq!(effect.behaviors[0].change, change);
        assert!(!effect.behaviors[0].hold);
        assert_eq!(state.model().diagnostics().count(), 0);
        assert_eq!(Parts::read(&package.encode(&state)?)?.text(PATH)?, original);
    }
    Ok(())
}

fn varied(text: ObjectId, shape: ObjectId) -> Vec<EffectNode> {
    let node = |target, effect, start| EffectNode {
        start,
        ..EffectNode::new(target, effect)
    };
    let mut items = vec![
        node(text, Effect::FadeIn, Start::Click),
        node(shape, Effect::Blink, Start::WithPrevious),
        node(shape, Effect::Appear, Start::AfterPrevious),
        node(text, Effect::FadeOut, Start::Object(shape)),
        node(shape, Effect::ZoomIn, Start::AfterPrevious),
        node(text, Effect::WipeIn, Start::Click),
        node(shape, Effect::GrowShrink, Start::WithBlock),
        node(shape, Effect::FloatOut, Start::AfterPrevious),
        node(text, Effect::Blink, Start::Object(shape)),
    ];
    items[0].delay_ms = 400;
    items[0].build = Build::Words;
    items[0].interval_ms = 90;
    items[1].repeat = None;
    items[2].delay_ms = 35;
    items[2].exit = End::HideOnClick;
    items[5].delay_ms = 300;
    items[5].repeat = None;
    items[5].repeat_for_ms = Some(1250);
    items[6].delay_ms = 100;
    items[6].stop_on_click = true;
    items[6].exit = End::Hide;
    items[7].exit = End::Reset;
    items
}

#[test]
fn mixed_branches_are_saved_after_one_main_sequence_in_every_format() -> Result<()> {
    for format in FORMATS {
        let parts = sample(format, varied)?;
        let xml = source(format, &parts)?;
        let kind = if let FileFormat::Pptx(class) = format {
            check_tree(xml, class)?;
            r#"nodeType="mainSeq""#
        } else {
            r#"presentation:node-type="main-sequence""#
        };
        assert_eq!(xml.matches(kind).count(), 1);
        let (package, doc, state) = open(&parts)?;
        let &[text, shape] = state.model().order() else {
            panic!()
        };
        let all = varied(text, shape);
        let mut expected = [&all[..3], &all[5..8], &all[3..5], &all[8..]].concat();
        assert_eq!(effects(&state)?, expected, "{format:?}");
        let page = state.model().slides()[0];
        let grown = doc.edit(state.version(), |tx| {
            tx.insert_animation(page, 8, EffectNode::new(shape, Effect::FlyOut))
        })?;
        expected.insert(6, EffectNode::new(shape, Effect::FlyOut));
        let saved = Parts::read(&package.encode(&grown)?)?;
        assert_eq!(source(format, &saved)?.matches(kind).count(), 1);
        assert_eq!(reread(&saved, &state)?, expected, "{format:?}");
        let cleared = doc.edit(grown.version(), |tx| {
            tx.set_slide_animations(page, Vec::new())
        })?;
        let saved = Parts::read(&package.encode(&cleared)?)?;
        assert!(reread(&saved, &state)?.is_empty());
        if matches!(format, FileFormat::Pptx(_)) {
            assert!(!source(format, &saved)?.contains("<p:timing"));
        }
    }
    Ok(())
}

fn sequence(restart: &str, seq: &str, next: &str, input: &str, steps: &str) -> String {
    format!(
        r#"<p:seq{seq}><p:cTn id="40"{restart} fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst>{input}</p:stCondLst><p:endSync evt="end" delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst>{steps}</p:childTnLst></p:cTn>{next}</p:seq>"#
    )
}

#[test]
fn interactive_sequences_keep_their_steps_restart_and_next_action() -> Result<()> {
    use eoc_model::{AnimationNext::*, AnimationRestart::*};
    const SEEK: &str = r#" concurrent="1" nextAc="seek""#;
    const QUIET: &str = r#" restart="whenNotActive""#;
    for class in CLASSES {
        let (empty, [text, shape]) = page(class)?;
        let bytes = empty.encode()?;
        let input = format!(
            r#"<p:cond evt="onClick" delay="0"><p:tgtEl><p:spTgt spid="{shape}"/></p:tgtEl></p:cond>"#
        );
        let other = input.replace(&format!(r#"spid="{shape}""#), &format!(r#"spid="{text}""#));
        let step = |id: u32, begin: &str| {
            let effect = entrance(id + 2, &text, "clickEffect", 0, 400);
            par(id, &at(begin), &par(id + 1, &at("0"), &effect))
        };
        let one = step(50, "0");
        let two = one.clone() + &step(60, "indefinite");
        let next = format!("<p:nextCondLst>{input}</p:nextCondLst>");
        for (restart, seq, next, steps, rules) in [
            (QUIET, SEEK, next.as_str(), &two, (WhenNotActive, Seek)),
            // MS-OI29500 names always as the default.
            ("", SEEK, &next, &two, (Always, Seek)),
            (r#" restart="never""#, SEEK, &next, &two, (Never, Seek)),
            (
                QUIET,
                r#" concurrent="1""#,
                &next,
                &two,
                (WhenNotActive, Keep),
            ),
            (QUIET, SEEK, "", &one, (WhenNotActive, Ignore)),
        ] {
            let mut parts = Parts::read(&bytes)?;
            let body = sequence(restart, seq, next, &input, steps);
            let original = install(&mut parts, class, &body, "")?;
            let (package, doc, state) = open(&parts)?;
            assert_eq!(state.model().diagnostics().count(), 0);
            let mut found = effects(&state)?;
            assert_eq!(found[0].branch_rules(), rules);
            assert_eq!(found.len(), if steps == &two { 2 } else { 1 });
            assert!(found[1..].iter().all(|n| n.branch == Branch::Continued));
            assert_eq!(Parts::read(&package.encode(&state)?)?.text(PATH)?, original);
            found[0].duration_ms = 900;
            let page = state.model().slides()[0];
            let edited = doc.edit(state.version(), |tx| {
                tx.replace_animation(page, 0, found[0].clone())
            })?;
            let saved = Parts::read(&package.encode(&edited)?)?;
            assert_eq!(reread(&saved, &state)?, found);
            check_tree(saved.text(PATH)?, class)?;
        }
        let foreign = format!("<p:nextCondLst>{other}</p:nextCondLst>");
        for (restart, seq, next, steps, lost) in [
            // Advancing by another object, a running step cut halfway, an unknown value.
            (QUIET, SEEK, foreign.as_str(), &one, 1),
            (QUIET, "", &next, &one, 1),
            (r#" restart="EOC""#, SEEK, &next, &two, 2),
            // The second step can never be reached.
            (QUIET, SEEK, "", &two, 1),
        ] {
            let mut parts = Parts::read(&bytes)?;
            let body = sequence(restart, seq, next, &input, steps);
            let original = install(&mut parts, class, &body, "")?;
            let (package, _, state) = open(&parts)?;
            let issues: Vec<_> = state.model().diagnostics().collect();
            assert_eq!(issues.len(), lost);
            assert!(
                issues
                    .iter()
                    .all(|d| d.effect.as_deref() == Some("entr 10"))
            );
            assert_eq!(Parts::read(&package.encode(&state)?)?.text(PATH)?, original);
        }
    }
    Ok(())
}
