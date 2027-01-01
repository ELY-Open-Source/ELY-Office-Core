//! Target parts and build lists, PresentationML §19.5 and the DrawingML chart build steps.
use super::*;
use common::{check, flag, number, push};
use eoc_model::{AnimationSplit as Split, Drawing, EditTarget, Object, Shape};

type Key = (u32, u32);
pub(super) type Entries<'a, 'i> = BTreeMap<Key, Node<'a, 'i>>;

fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key).ok_or(Error::Unrepresentable)
}

fn entry(n: Node<'_, '_>, p: &str) -> bool {
    n.tag_name().namespace() == Some(p)
        && matches!(
            n.tag_name().name(),
            "bldP" | "bldGraphic" | "bldDgm" | "bldOleChart"
        )
}

fn key(n: Node<'_, '_>) -> Result<Key> {
    Ok((number(attr(n, "spid")?)?, number(attr(n, "grpId")?)?))
}

pub(super) fn collect<'a, 'i>(
    timing: Node<'a, 'i>,
    p: &str,
    unsupported: &mut Vec<Node<'a, 'i>>,
) -> Entries<'a, 'i> {
    let mut result = BTreeMap::new();
    for n in timing.descendants().filter(|&n| entry(n, p)) {
        if key(n).map_or(true, |key| result.insert(key, n).is_some()) {
            unsupported.push(n);
        }
    }
    result
}

/// `charRg` counts UTF-16 units, with an exclusive end.
fn utf8(text: &str, unit: u32) -> Result<u32> {
    let mut count = 0;
    for (at, ch) in text
        .char_indices()
        .map(|(at, ch)| (at, ch.len_utf16()))
        .chain([(text.len(), 0)])
    {
        if count == unit as usize {
            return u32::try_from(at).map_err(|_| Error::Limit);
        }
        count += ch;
    }
    Err(Error::Unrepresentable)
}

fn utf16(text: &str, byte: u32) -> Result<usize> {
    let part = text.get(..byte as usize).ok_or(Error::Unrepresentable)?;
    Ok(part.encode_utf16().count())
}

fn step(name: &str, series: Option<&str>, category: Option<&str>) -> Result<Build> {
    let index = |value: Option<&str>| number(value.ok_or(Error::Unrepresentable)?);
    match name {
        "gridLegend" => Ok(Build::ChartFrame),
        "series" => Ok(Build::Series(index(series)?)),
        "category" => Ok(Build::Category(index(category)?)),
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn read_target(
    model: &Model,
    id: ObjectId,
    target: Node<'_, '_>,
    class: Conformance,
) -> Result<Build> {
    let p = class.presentation();
    let mut children = target.children().filter(Node::is_element);
    let Some(detail) = children.next() else {
        return Ok(Build::Whole);
    };
    check(children.next().is_none())?;
    if detail.has_tag_name((p, "bg")) {
        return Ok(Build::Background);
    }
    if detail.has_tag_name((p, "txEl")) {
        let edges =
            |range| Ok::<_, Error>((number(attr(range, "st")?)?, number(attr(range, "end")?)?));
        if let Some(range) = child(detail, p, "charRg")? {
            let (start, end) = edges(range)?;
            let text = EditTarget::Object(id)
                .text(model)
                .map_err(|_| Error::Unrepresentable)?;
            return Ok(Build::TextRange {
                start: utf8(text, start)?,
                end: utf8(text, end)?,
            });
        }
        let (first, last) = edges(required(detail, p, "pRg")?)?;
        check(first <= last)?;
        return Ok(Build::block(first, last));
    }
    if detail.has_tag_name((p, "graphicEl")) {
        let chart = required(detail, class.drawing(), "chart")?;
        return step(
            attr(chart, "bldStep")?,
            chart.attribute("seriesIdx"),
            chart.attribute("categoryIdx"),
        );
    }
    if detail.has_tag_name((p, "oleChartEl")) {
        let level = detail.attribute("lvl");
        return step(attr(detail, "type")?, level, level);
    }
    Err(Error::Unrepresentable)
}

pub(super) fn target(model: &Model, id: ObjectId, spid: u32, build: Build) -> Result<String> {
    let chart = |step: &str, series: i64, category: i64| {
        format!(
            r#"<p:graphicEl><a:chart seriesIdx="{series}" categoryIdx="{category}" bldStep="{step}"/></p:graphicEl>"#
        )
    };
    let inside = match build {
        Build::Background => "<p:bg/>".to_owned(),
        Build::Paragraph(row) => format!(r#"<p:txEl><p:pRg st="{row}" end="{row}"/></p:txEl>"#),
        Build::ParagraphRange { first, last } => {
            format!(r#"<p:txEl><p:pRg st="{first}" end="{last}"/></p:txEl>"#)
        }
        Build::TextRange { start, end } => {
            let text = EditTarget::Object(id).text(model)?;
            let (start, end) = (utf16(text, start)?, utf16(text, end)?);
            format!(r#"<p:txEl><p:charRg st="{start}" end="{end}"/></p:txEl>"#)
        }
        Build::ChartFrame => chart("gridLegend", -3, -3),
        Build::Series(at) => chart("series", at.into(), -4),
        Build::Category(at) => chart("category", -4, at.into()),
        Build::Missing => return Err(Error::Unrepresentable),
        Build::Whole
        | Build::Paragraphs
        | Build::Words
        | Build::Characters
        | Build::ListLevel(_) => String::new(),
    };
    Ok(format!(
        r#"<p:tgtEl><p:spTgt spid="{spid}">{inside}</p:spTgt></p:tgtEl>"#
    ))
}

/// PowerPoint requires both ends of `pRg` to be equal (MS-OI29500, Part 1 §19.5.56), so a longer range is
/// only kept from the source, never written for a new or changed effect.
pub(super) fn check_ranges(
    source: &[EffectNode],
    desired: &[EffectNode],
    page: SlideId,
) -> Result<()> {
    let range = |effect: &&EffectNode| matches!(effect.build, Build::ParagraphRange { .. });
    let mut known = source.iter().filter(range).collect::<Vec<_>>();
    for effect in desired.iter().filter(range) {
        let at = known
            .iter()
            .position(|old| *old == effect)
            .ok_or(Error::UnsupportedAnimation(page))?;
        known.swap_remove(at);
    }
    Ok(())
}

fn iterated(iter: Node<'_, '_>, p: &str, event: &mut EffectNode) -> Result<()> {
    let backwards = flag(iter.attribute("backwards"))?;
    let interval = if let Some(time) = child(iter, p, "tmAbs")? {
        number(attr(time, "val")?)?
    } else {
        let scale = percentage(attr(required(iter, p, "tmPct")?, "val")?)?;
        let raw = u64::from(scale) * u64::from(event.duration_ms);
        check(raw.is_multiple_of(100_000))?;
        u32::try_from(raw / 100_000).map_err(|_| Error::Limit)?
    };
    let split = match iter.attribute("type").unwrap_or("el") {
        "el" => Split::None,
        "wd" => Split::Words,
        "lt" => Split::Characters,
        _ => return Err(Error::Unrepresentable),
    };
    match (event.build, split) {
        (Build::Whole, Split::None) => event.build = Build::Paragraphs,
        (Build::Whole, Split::Words) => event.build = Build::Words,
        (Build::Whole, Split::Characters) => event.build = Build::Characters,
        // One explicit target is a single element, so there is nothing to space out.
        (_, Split::None) => return check(interval == 0 && !backwards),
        (Build::Paragraph(_) | Build::ParagraphRange { .. } | Build::TextRange { .. }, _) => {
            event.split = split;
        }
        _ => return Err(Error::Unrepresentable),
    }
    event.interval_ms = interval;
    event.backwards = backwards;
    Ok(())
}

fn chart_build(name: Option<&str>, build: Build) -> Result<()> {
    check(match build {
        Build::Series(_) => matches!(name, Some("series" | "seriesEl")),
        Build::Category(_) => matches!(name, Some("category" | "categoryEl")),
        Build::ChartFrame => true,
        Build::Whole => matches!(name, None | Some("allAtOnce")),
        _ => false,
    })
}

pub(super) fn read_steps(
    n: Node<'_, '_>,
    class: Conformance,
    listed: Option<Node<'_, '_>>,
    event: &mut EffectNode,
) -> Result<()> {
    let p = class.presentation();
    if let Some(iter) = child(n, p, "iterate")? {
        iterated(iter, p, event)?;
    }
    let Some(listed) = listed else {
        return Ok(());
    };
    match listed.tag_name().name() {
        "bldGraphic" => {
            if child(listed, p, "bldAsOne")?.is_some() {
                return check(event.build == Build::Whole);
            }
            let chart = required(required(listed, p, "bldSub")?, class.drawing(), "bldChart")?;
            return chart_build(chart.attribute("bld").or(Some("allAtOnce")), event.build);
        }
        "bldOleChart" => return chart_build(listed.attribute("bld"), event.build),
        "bldP" => {}
        _ => return Err(Error::Unrepresentable),
    }
    let explicit = matches!(
        event.build,
        Build::Paragraph(_) | Build::ParagraphRange { .. } | Build::Background
    );
    match listed.attribute("build") {
        None | Some("whole" | "allAtOnce") => Ok(()),
        Some("cust") => check(explicit || matches!(event.build, Build::TextRange { .. })),
        Some("p" | "byParagraph") if explicit => Ok(()),
        Some("p" | "byParagraph") => {
            let level = listed
                .attribute("bldLvl")
                .map(|level| {
                    number::<u8>(level)?
                        .checked_sub(1)
                        .ok_or(Error::Unrepresentable)
                })
                .transpose()?;
            (event.build, event.split) = match (event.build, level) {
                (Build::Whole | Build::Paragraphs, None) => (Build::Paragraphs, Split::None),
                (Build::Whole | Build::Paragraphs, Some(level)) => {
                    (Build::ListLevel(level), Split::None)
                }
                (Build::Words, Some(level)) => (Build::ListLevel(level), Split::Words),
                (Build::Characters, Some(level)) => (Build::ListLevel(level), Split::Characters),
                _ => return Err(Error::Unrepresentable),
            };
            Ok(())
        }
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn iterate(value: &EffectNode) -> String {
    let name = match (value.build, value.split) {
        (Build::Paragraphs, _) => "el",
        (Build::Words, _) | (_, Split::Words) => "wd",
        (Build::Characters, _) | (_, Split::Characters) => "lt",
        _ => return String::new(),
    };
    let backwards = if value.backwards {
        r#" backwards="1""#
    } else {
        ""
    };
    format!(
        r#"<p:iterate type="{name}"{backwards}><p:tmAbs val="{}"/></p:iterate>"#,
        value.interval_ms
    )
}

struct Group {
    key: Key,
    preset: (&'static str, u32),
    chart: bool,
    /// Whether the whole text box has a visible body.
    body: bool,
    parts: Vec<Build>,
}

/// Effects on different parts of one object share a build entry, as one entry describes them all.
#[derive(Default)]
pub(super) struct Builds(Vec<Group>);

fn rows(build: Build) -> Option<(u32, u32)> {
    match build {
        Build::Paragraph(at) => Some((at, at)),
        Build::ParagraphRange { first, last } => Some((first, last)),
        _ => None,
    }
}

fn joins(parts: &[Build], new: Build) -> bool {
    let shared = |build| {
        matches!(
            build,
            Build::Background | Build::ChartFrame | Build::Series(_) | Build::Category(_)
        ) || rows(build).is_some()
    };
    shared(new)
        && parts.iter().all(|&old| {
            let mixed = matches!(
                (old, new),
                (Build::Series(_), Build::Category(_)) | (Build::Category(_), Build::Series(_))
            );
            let overlaps = match (rows(old), rows(new)) {
                (Some(a), Some(b)) => a.0 <= b.1 && b.0 <= a.1,
                _ => old == new,
            };
            shared(old) && !mixed && !overlaps
        })
}

impl Builds {
    pub(super) fn group(
        &mut self,
        model: &Model,
        value: &EffectNode,
        spid: u32,
        preset: (&'static str, u32),
        next: &mut u32,
    ) -> Result<u32> {
        if let Some(group) = self.0.iter_mut().rev().find(|group| {
            group.key.0 == spid && group.preset == preset && joins(&group.parts, value.build)
        }) {
            group.parts.push(value.build);
            return Ok(group.key.1);
        }
        let id = *next;
        *next = id.checked_add(1).ok_or(Error::Limit)?;
        let object = model.object(value.target)?;
        let chart = matches!(object, Object::Chart(_));
        let text = matches!(
            object,
            Object::Drawing(Drawing {
                shape: Shape::TextBox(_),
                ..
            })
        );
        if text || chart && value.build != Build::Background {
            let body = text && {
                let style = model.effective_box(value.target)?.style;
                style.fill.is_some() || style.stroke.is_some()
            };
            self.0.push(Group {
                key: (spid, id),
                preset,
                chart,
                body,
                parts: vec![value.build],
            });
        }
        Ok(id)
    }

    pub(super) fn xml(&self, class: Conformance) -> Result<String> {
        let (p, a) = (class.presentation(), class.drawing());
        let mut result = String::new();
        for Group {
            key: (spid, id),
            chart,
            body,
            parts,
            ..
        } in &self.0
        {
            let start = format!(r#"xmlns:p="{p}" spid="{spid}" grpId="{id}""#);
            let item = if *chart {
                let content = if parts.contains(&Build::Whole) {
                    "<p:bldAsOne/>".to_owned()
                } else {
                    let kind = if parts.iter().any(|b| matches!(b, Build::Series(_))) {
                        "series"
                    } else if parts.iter().any(|b| matches!(b, Build::Category(_))) {
                        "category"
                    } else {
                        "allAtOnce"
                    };
                    let frame = u8::from(parts.contains(&Build::ChartFrame));
                    format!(
                        r#"<p:bldSub><a:bldChart xmlns:a="{a}" bld="{kind}" animBg="{frame}"/></p:bldSub>"#
                    )
                };
                format!("<p:bldGraphic {start}>{content}</p:bldGraphic>")
            } else {
                let order = parts.iter().filter_map(|b| rows(*b)).collect::<Vec<_>>();
                let mut attrs = match parts[0] {
                    Build::ListLevel(level) => {
                        format!(r#" build="p" bldLvl="{}""#, u32::from(level) + 1)
                    }
                    Build::Words | Build::Characters => r#" build="allAtOnce""#.to_owned(),
                    Build::TextRange { .. } => r#" build="cust""#.to_owned(),
                    Build::Paragraphs => r#" build="p""#.to_owned(),
                    _ if !order.is_empty() => r#" build="p""#.to_owned(),
                    _ => String::new(),
                };
                if order.len() > 1 && order.is_sorted_by(|a, b| a > b) {
                    attrs.push_str(r#" rev="1""#);
                }
                if parts.contains(&Build::Background) || *body && parts.contains(&Build::Whole) {
                    attrs.push_str(r#" animBg="1""#);
                }
                format!("<p:bldP {start}{attrs}/>")
            };
            push(&mut result, &item)?;
        }
        Ok(result)
    }
}

/// The build entry of an effect node, found through the shape its first behavior changes.
fn binding(n: Node<'_, '_>, p: &str) -> Result<Option<Key>> {
    let Some(group) = n.attribute("grpId") else {
        return Ok(None);
    };
    let shape = child(n, p, "childTnLst")?
        .and_then(|b| b.descendants().find(|n| n.has_tag_name((p, "spTgt"))));
    shape
        .and_then(|shape| shape.attribute("spid"))
        .map(|spid| Ok((number(spid)?, number(group)?)))
        .transpose()
}

/// Entries used by removed effects and by no effect that stays. A list cannot be empty, so when
/// nothing is added and every entry goes, the list itself is returned.
pub(super) fn orphans<'a, 'i>(
    timing: Node<'a, 'i>,
    p: &str,
    cuts: &[Node<'a, 'i>],
    added: bool,
) -> Result<Vec<Node<'a, 'i>>> {
    let cuts = cuts
        .iter()
        .map(|n| n.range().start)
        .collect::<BTreeSet<_>>();
    let mut removed = BTreeSet::new();
    let mut kept = BTreeSet::new();
    for n in timing.descendants().filter(|n| n.has_tag_name((p, "cTn"))) {
        if let Some(key) = binding(n, p)? {
            if n.ancestors().any(|n| cuts.contains(&n.range().start)) {
                removed.insert(key);
            } else {
                kept.insert(key);
            }
        }
    }
    let Some(list) = child(timing, p, "bldLst")? else {
        return Ok(Vec::new());
    };
    let stale = list
        .children()
        .filter(|&n| entry(n, p))
        .filter(|&n| key(n).is_ok_and(|key| removed.contains(&key) && !kept.contains(&key)))
        .collect::<Vec<_>>();
    let count = list.children().filter(Node::is_element).count();
    if !added && !stale.is_empty() && stale.len() == count {
        return Ok(vec![list]);
    }
    Ok(stale)
}
