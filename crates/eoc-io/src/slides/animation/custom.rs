//! Behaviors of effects that have no preset here, ECMA-376 Part 1 §19.5 and MS-OI29500 §19.5.
use super::common::{check, flag, number};
use super::*;
use eoc_model::{
    AnimatedProperty as Property, BEHAVIOR_SCALE, Behavior, BehaviorChange as Change, BehaviorKey,
    CustomEffect, EffectClass, RevealPattern as Pattern,
};

type Target = (u32, ObjectId, Build);

fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key).ok_or(Error::Unrepresentable)
}

fn property(name: &str) -> Option<Property> {
    Some(match name {
        "ppt_x" => Property::X,
        "ppt_y" => Property::Y,
        "ppt_w" => Property::Width,
        "ppt_h" => Property::Height,
        "ppt_r" | "r" | "style.rotation" => Property::Angle,
        "style.opacity" => Property::Opacity,
        "xshear" => Property::Shear,
        _ => return None,
    })
}

fn property_name(value: Property) -> &'static str {
    match value {
        Property::X => "ppt_x",
        Property::Y => "ppt_y",
        Property::Width => "ppt_w",
        Property::Height => "ppt_h",
        Property::Angle => "style.rotation",
        Property::Opacity => "style.opacity",
        Property::Shear => "xshear",
    }
}

const REVEALS: [(&str, Pattern); 33] = {
    use Direction::*;
    use Pattern::*;
    [
        ("wipe(up)", Wipe(Up)),
        ("wipe(right)", Wipe(Right)),
        ("wipe(down)", Wipe(Down)),
        ("wipe(left)", Wipe(Left)),
        ("barn(inVertical)", barn(true, false)),
        ("barn(inHorizontal)", barn(false, false)),
        ("barn(outVertical)", barn(true, true)),
        ("barn(outHorizontal)", barn(false, true)),
        ("blinds(horizontal)", Blinds { vertical: false }),
        ("blinds(vertical)", Blinds { vertical: true }),
        ("box(in)", Box { out: false }),
        ("box(out)", Box { out: true }),
        ("checkerboard(across)", Checkerboard { down: false }),
        ("checkerboard(down)", Checkerboard { down: true }),
        ("circle(in)", Circle { out: false }),
        ("circle(out)", Circle { out: true }),
        ("diamond(in)", Diamond { out: false }),
        ("diamond(out)", Diamond { out: true }),
        ("dissolve", Dissolve),
        ("plus(in)", Plus { out: false }),
        ("plus(out)", Plus { out: true }),
        ("randombar(horizontal)", RandomBars { vertical: false }),
        ("randombar(vertical)", RandomBars { vertical: true }),
        ("strips(downLeft)", Strips(DownLeft)),
        ("strips(downRight)", Strips(DownRight)),
        ("strips(upLeft)", Strips(UpLeft)),
        ("strips(upRight)", Strips(UpRight)),
        ("wedge", Wedge),
        ("wheel(1)", Wheel { spokes: 1 }),
        ("wheel(2)", Wheel { spokes: 2 }),
        ("wheel(3)", Wheel { spokes: 3 }),
        ("wheel(4)", Wheel { spokes: 4 }),
        ("wheel(8)", Wheel { spokes: 8 }),
    ]
};

const fn barn(vertical: bool, out: bool) -> Pattern {
    Pattern::Barn { vertical, out }
}

fn names<'a>(behavior: Node<'a, '_>, p: &str) -> Result<Vec<&'a str>> {
    Ok(match child(behavior, p, "attrNameLst")? {
        Some(list) => list
            .children()
            .filter(|n| n.has_tag_name((p, "attrName")))
            .map(|n| n.text().unwrap_or_default().trim())
            .collect(),
        None => Vec::new(),
    })
}

/// The value of a key or of `to`, as a number or a formula.
fn value<'a>(holder: Node<'a, '_>, p: &str) -> Result<&'a str> {
    let mut nodes = holder.children().filter(Node::is_element);
    let node = nodes.next().ok_or(Error::Unrepresentable)?;
    check(
        nodes.next().is_none()
            && ["strVal", "fltVal", "intVal"]
                .iter()
                .any(|name| node.has_tag_name((p, *name))),
    )?;
    attr(node, "val")
}

/// PowerPoint wraps the values of from, to and by in brackets, because pairs are allowed there.
fn single(text: Option<&str>) -> Result<Option<String>> {
    text.map(|text| {
        check(!text.is_empty() && !text.contains(','))?;
        Ok(text.to_owned())
    })
    .transpose()
}

fn pair(action: Node<'_, '_>, p: &str, name: &str) -> Result<Option<[u32; 2]>> {
    child(action, p, name)?
        .map(|n| Ok([percentage(attr(n, "x")?)?, percentage(attr(n, "y")?)?]))
        .transpose()
}

fn pace(text: &str) -> Result<Vec<[u32; 2]>> {
    let share = |text: &str| -> Result<u32> {
        let value = number::<f64>(text)? * f64::from(BEHAVIOR_SCALE);
        check((0. ..=f64::from(BEHAVIOR_SCALE)).contains(&value))?;
        Ok(value.round() as u32)
    };
    text.split(';')
        .map(|point| {
            let (at, to) = point.split_once(',').ok_or(Error::Unrepresentable)?;
            Ok([share(at)?, share(to)?])
        })
        .collect()
}

fn flash(action: Node<'_, '_>, p: &str) -> Result<Change> {
    check(
        action.attribute("calcmode") == Some("discrete")
            && matches!(action.attribute("valueType"), None | Some("str")),
    )?;
    let keys = required(action, p, "tavLst")?
        .children()
        .filter(Node::is_element);
    keys.map(|key| {
        check(key.has_tag_name((p, "tav")) && key.attribute("fmla").is_none_or(str::is_empty))?;
        let shown = match value(required(key, p, "val")?, p)? {
            "visible" => true,
            "hidden" => false,
            _ => return Err(Error::Unrepresentable),
        };
        Ok((percentage(attr(key, "tm")?)?, shown))
    })
    .collect::<Result<_>>()
    .map(Change::Flash)
}

fn change(action: Node<'_, '_>, names: &[&str], p: &str) -> Result<Change> {
    let entering = || match action.attribute("transition") {
        Some("in") => Ok(true),
        Some("out") => Ok(false),
        _ => Err(Error::Unrepresentable),
    };
    let turn = |name: &str| action.attribute(name).map(number::<i32>).transpose();
    Ok(match action.tag_name().name() {
        "set" => {
            let to = value(required(action, p, "to")?, p)?;
            match (names, to) {
                (["style.visibility"], "visible") => Change::Visible(true),
                (["style.visibility"], "hidden") => Change::Visible(false),
                ([name], to) => {
                    let property = property(name).ok_or(Error::Unrepresentable)?;
                    Change::Keys {
                        property,
                        keys: vec![BehaviorKey {
                            at: 0,
                            value: to.to_owned(),
                            formula: None,
                        }],
                        discrete: true,
                    }
                }
                _ => return Err(Error::Unrepresentable),
            }
        }
        "animEffect" => {
            check(child(action, p, "progress")?.is_none())?;
            if let Some(settings) = action.attribute("prLst") {
                if action.attribute("filter") == Some("image") {
                    check(!action.has_attribute("transition"))?;
                    return Ok(Change::Browser);
                }
                check(settings.trim_start().starts_with("gradientSize"))?;
            }
            let entering = entering()?;
            let filter = attr(action, "filter")?;
            if filter == "fade" {
                return Ok(Change::Fade { entering });
            }
            let mut known = REVEALS.iter();
            let pattern = known.find(|(name, _)| *name == filter);
            let pattern = pattern.ok_or(Error::Unrepresentable)?.1;
            Change::Reveal { entering, pattern }
        }
        "anim" => {
            let [name] = names else {
                return Err(Error::Unrepresentable);
            };
            if *name == "style.visibility" {
                return flash(action, p);
            }
            let property = property(name).ok_or(Error::Unrepresentable)?;
            check(matches!(action.attribute("valueType"), None | Some("num")))?;
            let discrete = match action.attribute("calcmode") {
                None | Some("lin") => false,
                Some("discrete") => true,
                _ => return Err(Error::Unrepresentable),
            };
            if let Some(list) = child(action, p, "tavLst")? {
                let keys = list
                    .children()
                    .filter(Node::is_element)
                    .map(|key| {
                        check(key.has_tag_name((p, "tav")))?;
                        Ok(BehaviorKey {
                            at: percentage(attr(key, "tm")?)?,
                            value: value(required(key, p, "val")?, p)?.to_owned(),
                            formula: key
                                .attribute("fmla")
                                .filter(|text| !text.is_empty())
                                .map(str::to_owned),
                        })
                    })
                    .collect::<Result<_>>()?;
                return Ok(Change::Keys {
                    property,
                    keys,
                    discrete,
                });
            }
            check(!discrete)?;
            Change::Between {
                property,
                from: single(action.attribute("from"))?,
                to: single(action.attribute("to"))?,
                by: single(action.attribute("by"))?,
            }
        }
        "animMotion" => Change::Move {
            path: attr(action, "path")?.to_owned(),
            guide: decode::guide(action, p)?,
        },
        "animScale" => {
            check(!flag(action.attribute("zoomContents"))?)?;
            let to = pair(action, p, "to")?;
            // Office ignores the distance as soon as there is an end (MS-OI29500 §19.5.6).
            let by = pair(action, p, "by")?.filter(|_| to.is_none());
            Change::Scale {
                from: pair(action, p, "from")?,
                to,
                by,
            }
        }
        "animRot" => Change::Turn {
            from: turn("from")?,
            to: turn("to")?,
            by: turn("by")?,
        },
        _ => return Err(Error::Unrepresentable),
    })
}

fn behavior(action: Node<'_, '_>, class: Conformance) -> Result<Behavior> {
    let p = class.presentation();
    check(action.tag_name().namespace() == Some(p))?;
    let common = required(action, p, "cBhvr")?;
    let time = required(common, p, "cTn")?;
    check(
        !time.has_attribute("repeatDur")
            && ["endCondLst", "endSync", "iterate", "subTnLst"]
                .iter()
                .all(|name| !time.children().any(|c| c.has_tag_name((p, *name))))
            && matches!(common.attribute("xfrmType"), None | Some("pt"))
            && !["from", "to", "by"]
                .iter()
                .any(|key| common.has_attribute(*key)),
    )?;
    let change = change(action, &names(common, p)?, p)?;
    let delay_ms = match child(time, p, "stCondLst")? {
        None => 0,
        Some(list) => {
            let mut starts = list.children().filter(Node::is_element);
            let start = starts.next().ok_or(Error::Unrepresentable)?;
            check(
                starts.next().is_none()
                    && start.children().all(|n| !n.is_element())
                    && !start.has_attribute("evt"),
            )?;
            number(start.attribute("delay").unwrap_or("0"))?
        }
    };
    let instant = matches!(change, Change::Visible(_));
    let mut result = Behavior::new(change, 0);
    result.delay_ms = delay_ms;
    result.duration_ms = match time.attribute("dur") {
        Some("indefinite") => None,
        None if instant => Some(1),
        value => {
            let ms = number(value.ok_or(Error::Unrepresentable)?)?;
            Some(decode::sped(ms, decode::speed(time)?)?)
        }
    };
    result.repeat = match time.attribute("repeatCount") {
        None => 1000,
        Some(count) => number(count)?,
    };
    result.auto_reverse = flag(time.attribute("autoRev"))?;
    result.accelerate = percentage(time.attribute("accel").unwrap_or("0"))?;
    result.decelerate = percentage(time.attribute("decel").unwrap_or("0"))?;
    result.hold = match time.attribute("fill") {
        Some("hold" | "freeze") => true,
        None | Some("remove") => false,
        _ => return Err(Error::Unrepresentable),
    };
    // PowerPoint 16.0.20625 knows only base, which replaces, and sum. It plays mult as base.
    result.adds = match common.attribute("additive") {
        None | Some("base" | "repl" | "mult") => false,
        Some("sum") => true,
        _ => return Err(Error::Unrepresentable),
    };
    result.accumulates = match common.attribute("accumulate") {
        None | Some("none") => false,
        Some("always") => true,
        _ => return Err(Error::Unrepresentable),
    };
    result.context = common.attribute("rctx").map(str::to_owned);
    result.settings = action.attribute("prLst").map(str::to_owned);
    if let Some(points) = time.attribute("tmFilter") {
        result.pace = pace(points)?;
    }
    Ok(result)
}

pub(super) fn read(
    n: Node<'_, '_>,
    class: Conformance,
    bind: impl Fn(Node<'_, '_>) -> Result<Target>,
) -> Result<(CustomEffect, Target)> {
    let p = class.presentation();
    let kind = match n.attribute("presetClass") {
        Some("entr") => EffectClass::Entrance,
        Some("exit") => EffectClass::Exit,
        Some("emph") => EffectClass::Emphasis,
        Some("path") => EffectClass::Path,
        _ => return Err(Error::Unrepresentable),
    };
    let mut target = None;
    let mut behaviors = Vec::new();
    for action in required(n, p, "childTnLst")?
        .children()
        .filter(Node::is_element)
    {
        let shape = required(
            required(required(action, p, "cBhvr")?, p, "tgtEl")?,
            p,
            "spTgt",
        )?;
        let bound = bind(shape)?;
        check(target.replace(bound).is_none_or(|old| old == bound))?;
        behaviors.push(behavior(action, class)?);
    }
    let kept = |name: &str| {
        n.attribute(name)
            .filter(|value| *value != "0")
            .map(str::to_owned)
    };
    Ok((
        CustomEffect {
            class: kind,
            preset: kept("presetID"),
            variant: kept("presetSubtype"),
            behaviors,
        },
        target.ok_or(Error::Unrepresentable)?,
    ))
}

fn literal(text: &str) -> Result<String> {
    let tag = if text.trim().parse::<f64>().is_ok() {
        "fltVal"
    } else {
        "strVal"
    };
    Ok(format!(r#"<p:{tag} val="{}"/>"#, escape(text)?))
}

fn share(value: u32) -> String {
    let text = format!("{:.5}", f64::from(value) / f64::from(BEHAVIOR_SCALE));
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn attributes(class: Conformance, item: &Behavior) -> String {
    let duration = item
        .duration_ms
        .map_or_else(|| "indefinite".to_owned(), |ms| ms.to_string());
    let mut result = format!(r#" dur="{duration}""#);
    if item.repeat != 1000 {
        result.push_str(&format!(r#" repeatCount="{}""#, item.repeat));
    }
    if item.auto_reverse {
        result.push_str(r#" autoRev="1""#);
    }
    for (name, value) in [("accel", item.accelerate), ("decel", item.decelerate)] {
        if value != 0 {
            result.push_str(&format!(r#" {name}="{}""#, measure(class, value)));
        }
    }
    if item.hold {
        result.push_str(r#" fill="hold""#);
    }
    if !item.pace.is_empty() {
        let points = item.pace.iter().map(|[at, to]| (share(*at), share(*to)));
        let points = points
            .map(|(at, to)| format!("{at}, {to}"))
            .collect::<Vec<_>>();
        result.push_str(&format!(r#" tmFilter="{}""#, points.join("; ")));
    }
    result
}

fn write_one(item: &Behavior, class: Conformance, id: u32, target: &str) -> Result<String> {
    let start = format!(
        r#"<p:stCondLst><p:cond delay="{}"/></p:stCondLst>"#,
        item.delay_ms
    );
    let mut rules = String::new();
    if item.adds {
        rules.push_str(r#" additive="sum""#);
    }
    if item.accumulates {
        rules.push_str(r#" accumulate="always""#);
    }
    if let Some(context) = &item.context {
        rules.push_str(&format!(r#" rctx="{}""#, escape(context)?));
    }
    let settings = match &item.settings {
        Some(text) => format!(r#" prLst="{}""#, escape(text)?),
        None => String::new(),
    };
    let time = attributes(class, item);
    let common = |names: &[&str]| {
        let list = if names.is_empty() {
            String::new()
        } else {
            let names = names
                .iter()
                .map(|name| format!("<p:attrName>{name}</p:attrName>"));
            format!(
                "<p:attrNameLst>{}</p:attrNameLst>",
                names.collect::<String>()
            )
        };
        format!(r#"<p:cBhvr{rules}><p:cTn id="{id}"{time}>{start}</p:cTn>{target}{list}</p:cBhvr>"#)
    };
    let effect = |entering, filter: &str| {
        let mode = if entering { "in" } else { "out" };
        format!(
            r#"<p:animEffect transition="{mode}" filter="{filter}"{settings}>{}</p:animEffect>"#,
            common(&[])
        )
    };
    Ok(match &item.change {
        Change::Visible(shown) => {
            let to = if *shown { "visible" } else { "hidden" };
            format!(
                r#"<p:set>{}<p:to><p:strVal val="{to}"/></p:to></p:set>"#,
                common(&["style.visibility"])
            )
        }
        Change::Browser => format!(
            r#"<p:animEffect filter="image"{settings}>{}</p:animEffect>"#,
            common(&[])
        ),
        Change::Fade { entering } => effect(*entering, "fade"),
        Change::Reveal { entering, pattern } => {
            let mut known = REVEALS.iter();
            let name = known.find(|(_, known)| known == pattern);
            effect(*entering, name.ok_or(Error::Unrepresentable)?.0)
        }
        Change::Flash(keys) => {
            let keys = keys.iter().map(|(at, shown)| {
                let (at, to) = (
                    measure(class, *at),
                    if *shown { "visible" } else { "hidden" },
                );
                format!(r#"<p:tav tm="{at}"><p:val><p:strVal val="{to}"/></p:val></p:tav>"#)
            });
            format!(
                r#"<p:anim calcmode="discrete" valueType="str">{}<p:tavLst>{}</p:tavLst></p:anim>"#,
                common(&["style.visibility"]),
                keys.collect::<String>()
            )
        }
        Change::Keys {
            property,
            keys,
            discrete: true,
        } if keys.len() == 1 && keys[0].at == 0 && keys[0].formula.is_none() => format!(
            r#"<p:set>{}<p:to><p:strVal val="{}"/></p:to></p:set>"#,
            common(&[property_name(*property)]),
            escape(&keys[0].value)?
        ),
        Change::Keys {
            property,
            keys,
            discrete,
        } => {
            let mut list = String::new();
            for key in keys {
                let formula = match &key.formula {
                    Some(text) => format!(r#" fmla="{}""#, escape(text)?),
                    None => String::new(),
                };
                let at = measure(class, key.at);
                let value = literal(&key.value)?;
                common::push(
                    &mut list,
                    &format!(r#"<p:tav tm="{at}"{formula}><p:val>{value}</p:val></p:tav>"#),
                )?;
            }
            let mode = if *discrete { "discrete" } else { "lin" };
            format!(
                r#"<p:anim calcmode="{mode}" valueType="num">{}<p:tavLst>{list}</p:tavLst></p:anim>"#,
                common(&[property_name(*property)])
            )
        }
        Change::Between {
            property,
            from,
            to,
            by,
        } => {
            let mut ends = String::new();
            for (name, value) in [("from", from), ("to", to), ("by", by)] {
                if let Some(value) = value {
                    ends.push_str(&format!(r#" {name}="{}""#, escape(value)?));
                }
            }
            format!(
                r#"<p:anim{ends} calcmode="lin" valueType="num">{}</p:anim>"#,
                common(&[property_name(*property)])
            )
        }
        Change::Move { path, guide } => {
            let (attrs, center) = encode::guide(class, guide)?;
            format!(
                r#"<p:animMotion path="{}" {attrs}>{}{center}</p:animMotion>"#,
                escape(path)?,
                common(&["ppt_x", "ppt_y"])
            )
        }
        Change::Scale { from, to, by } => {
            let mut points = String::new();
            for (name, value) in [("by", by), ("from", from), ("to", to)] {
                if let Some([x, y]) = value {
                    let (x, y) = (measure(class, *x), measure(class, *y));
                    points.push_str(&format!(r#"<p:{name} x="{x}" y="{y}"/>"#));
                }
            }
            format!("<p:animScale>{}{points}</p:animScale>", common(&[]))
        }
        Change::Turn { from, to, by } => {
            let mut ends = String::new();
            for (name, value) in [("by", by), ("from", from), ("to", to)] {
                if let Some(value) = value {
                    ends.push_str(&format!(r#" {name}="{value}""#));
                }
            }
            format!("<p:animRot{ends}>{}</p:animRot>", common(&["r"]))
        }
    })
}

/// The class, number and variant of the preset, as the attributes of an effect node.
pub(super) fn preset(value: &CustomEffect) -> Result<(&'static str, u32, u32)> {
    let class = match value.class {
        EffectClass::Entrance => "entr",
        EffectClass::Exit => "exit",
        EffectClass::Emphasis => "emph",
        EffectClass::Path => "path",
    };
    let code = |text: &Option<String>| text.as_deref().map_or(Ok(0), number::<u32>);
    Ok((class, code(&value.preset)?, code(&value.variant)?))
}

pub(super) fn write(
    value: &CustomEffect,
    class: Conformance,
    target: &str,
    mut fresh: impl FnMut() -> Result<u32>,
) -> Result<String> {
    let mut result = String::new();
    for item in &value.behaviors {
        let id = fresh()?;
        common::push(&mut result, &write_one(item, class, id, target)?)?;
    }
    Ok(result)
}
