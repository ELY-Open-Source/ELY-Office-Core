use super::*;
use common::{check, groups, interactive, number, push};
use encode::Writer;
use tree::ordered;

fn list<'a, 'i>(timing: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    let Some(times) = child(timing, p, "tnLst")? else {
        return Ok(None);
    };
    let Some(par) = child(times, p, "par")? else {
        return Ok(None);
    };
    let master = required(par, p, "cTn")?;
    check(master.attribute("nodeType") == Some("tmRoot"))?;
    Ok(Some(required(master, p, "childTnLst")?))
}

fn root(class: Conformance, id: u32, content: &str) -> String {
    let p = class.presentation();
    format!(
        r#"<p:par xmlns:p="{p}"><p:cTn id="{id}" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>{content}</p:childTnLst></p:cTn></p:par>"#
    )
}

fn steps(
    writer: &mut Writer,
    model: &Model,
    groups: &[&[EffectNode]],
    main: Option<u32>,
) -> Result<String> {
    let mut result = String::new();
    for group in groups {
        push(&mut result, &writer.group(model, group, main)?)?;
    }
    Ok(result)
}

fn sequences(writer: &mut Writer, model: &Model, values: &[EffectNode]) -> Result<String> {
    let groups = groups(values);
    let (main, branches) =
        groups.split_at(groups.partition_point(|group| !interactive(&group[0].start)));
    let mut result = String::new();
    if !main.is_empty() {
        let id = writer.id()?;
        let body = steps(writer, model, main, Some(id))?;
        push(&mut result, &writer.main(id, &body))?;
    }
    push(&mut result, &steps(writer, model, branches, None)?)?;
    Ok(result)
}

fn main_id(slot: Node<'_, '_>, p: &str) -> Result<Option<u32>> {
    slot.ancestors()
        .find(|n| n.has_tag_name((p, "cTn")) && n.attribute("nodeType") == Some("mainSeq"))
        .and_then(|n| n.attribute("id"))
        .map(number)
        .transpose()
}

/// Whether removing the cut nodes leaves no timing content on the slide.
fn vacated(
    timing: Node<'_, '_>,
    root: Node<'_, '_>,
    p: &str,
    cuts: &[Node<'_, '_>],
    builds: &BTreeSet<(u32, u32)>,
) -> Result<bool> {
    if !root
        .children()
        .filter(Node::is_element)
        .all(|n| cuts.contains(&n))
    {
        return Ok(false);
    }
    for part in timing.children().filter(Node::is_element) {
        if part.has_tag_name((p, "bldLst")) {
            for item in part.children().filter(Node::is_element) {
                let (Some(shape), Some(group)) = (item.attribute("spid"), item.attribute("grpId"))
                else {
                    return Ok(false);
                };
                if !item.has_tag_name((p, "bldP"))
                    || !builds.contains(&(number(shape)?, number(group)?))
                {
                    return Ok(false);
                }
            }
        } else if !part.has_tag_name((p, "tnLst")) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn known(n: Node<'_, '_>, p: &str, a: &str, ids: &BTreeSet<usize>) -> bool {
    if n.is_text() {
        return n.text().is_none_or(|s| {
            s.trim().is_empty()
                || n.parent_element()
                    .is_some_and(|m| m.has_tag_name((p, "attrName")))
        });
    }
    if !n.is_element() {
        return false;
    }
    if decode::candidate(n, p) && !ids.contains(&n.range().start) {
        return false;
    }
    let name = n.tag_name();
    let supported = (name.namespace() == Some(p)
        && matches!(
            name.name(),
            "seq"
                | "par"
                | "cTn"
                | "childTnLst"
                | "subTnLst"
                | "stCondLst"
                | "cond"
                | "tn"
                | "tgtEl"
                | "spTgt"
                | "txEl"
                | "pRg"
                | "bg"
                | "graphicEl"
                | "oleChartEl"
                | "set"
                | "anim"
                | "animScale"
                | "animMotion"
                | "rCtr"
                | "animEffect"
                | "cBhvr"
                | "attrNameLst"
                | "attrName"
                | "to"
                | "from"
                | "by"
                | "strVal"
                | "fltVal"
                | "tavLst"
                | "tav"
                | "val"
                | "iterate"
                | "tmPct"
                | "tmAbs"
                | "prevCondLst"
                | "nextCondLst"
                | "sldTgt"
                | "bldP"
                | "endCondLst"
                | "endSync"
                | "rtn"
        ))
        || n.has_tag_name((a, "chart"))
        || n.has_tag_name((P14, "bmkTgt"));
    supported
        && n.attributes().all(|v| {
            v.namespace().is_none()
                && (v.name() == "animBg" && matches!(n.attribute("build"), None | Some("whole"))
                    || matches!(
                        v.name(),
                        "id" | "dur"
                            | "repeatDur"
                            | "evtFilter"
                            | "display"
                            | "override"
                            | "fill"
                            | "evt"
                            | "delay"
                            | "nodeType"
                            | "presetClass"
                            | "presetID"
                            | "presetSubtype"
                            | "grpId"
                            | "accel"
                            | "decel"
                            | "autoRev"
                            | "repeatCount"
                            | "spid"
                            | "transition"
                            | "filter"
                            | "val"
                            | "type"
                            | "st"
                            | "end"
                            | "bldStep"
                            | "seriesIdx"
                            | "categoryIdx"
                            | "lvl"
                            | "bmkName"
                            | "afterEffect"
                            | "masterRel"
                            | "origin"
                            | "path"
                            | "pathEditMode"
                            | "rAng"
                            | "ptsTypes"
                            | "x"
                            | "y"
                            | "additive"
                            | "calcmode"
                            | "valueType"
                            | "tm"
                            | "from"
                            | "to"
                            | "concurrent"
                            | "nextAc"
                            | "restart"
                            | "build"
                            | "bldLvl"
                    ))
        })
}

fn safe(node: Node<'_, '_>, class: Conformance, ids: &BTreeSet<usize>) -> bool {
    node.descendants()
        .all(|n| known(n, class.presentation(), class.drawing(), ids))
}

fn take_removed(
    node: Node<'_, '_>,
    p: &str,
    removed: &mut BTreeSet<u32>,
    builds: &mut BTreeSet<(u32, u32)>,
) -> Result<()> {
    for n in node.descendants().filter(|n| n.has_tag_name((p, "cTn"))) {
        if let Some(id) = n.attribute("id") {
            removed.insert(number(id)?);
        }
        if let Some(group) = n.attribute("grpId")
            && let Some(shape) = child(n, p, "childTnLst")?
                .and_then(|b| b.descendants().find(|n| n.has_tag_name((p, "spTgt"))))
            && let Some(key) = shape.attribute("spid")
        {
            builds.insert((number(key)?, number(group)?));
        }
    }
    Ok(())
}

fn fragment<'a, 'i>(node: Node<'a, 'i>, p: &str, root: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let mut cursor = node;
    while let Some(parent) = cursor.parent_element() {
        if parent == root {
            return Ok(cursor);
        }
        if parent.has_tag_name((p, "childTnLst"))
            && parent
                .parent_element()
                .is_some_and(|n| n.attribute("nodeType") == Some("mainSeq"))
        {
            return Ok(cursor);
        }
        cursor = parent;
    }
    Err(Error::Unrepresentable)
}

fn rewrite<'a, 'i>(
    model: &Model,
    timing: Node<'a, 'i>,
    class: Conformance,
    targets: BTreeMap<u32, ObjectId>,
    scan: decode::Scan<'a, 'i>,
    desired: &[EffectNode],
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let mut writer = Writer::new(timing, class, targets)?;
    let valid = scan
        .effects
        .iter()
        .map(|(n, _)| n.range().start)
        .collect::<BTreeSet<_>>();
    let mut removed = BTreeSet::new();
    let mut builds = BTreeSet::new();
    if let Some(root) = list(timing, p)? {
        let mut slots = Vec::new();
        let mut values: Vec<Vec<&EffectNode>> = Vec::new();
        for (node, value) in &scan.effects {
            let item = fragment(*node, p, root)?;
            if slots.last() != Some(&item) {
                slots.push(item);
                values.push(Vec::new());
            }
            values.last_mut().ok_or(Error::Unrepresentable)?.push(value);
        }
        let groups = groups(desired);
        let same_slots = slots.len() == groups.len()
            && slots.iter().zip(&groups).all(|(slot, group)| {
                let branch = slot.has_tag_name((p, "seq"));
                branch == interactive(&group[0].start)
                    && (branch || slot.parent_element() != Some(root))
            });
        let mut cuts = Vec::new();
        if same_slots {
            for ((slot, old), group) in slots.into_iter().zip(values).zip(groups) {
                if old.into_iter().eq(group) {
                    continue;
                }
                check(safe(slot, class, &valid))?;
                cuts.push(slot);
                let main = main_id(slot, p)?;
                edits.replace(slot.range(), writer.group(model, group, main)?);
            }
        } else {
            let mut sections = BTreeMap::new();
            for slot in slots {
                let top = slot
                    .ancestors()
                    .find(|n| n.parent_element() == Some(root))
                    .ok_or(Error::Unrepresentable)?;
                let whole = *sections
                    .entry(top.range().start)
                    .or_insert_with(|| safe(top, class, &valid));
                if whole {
                    if cuts.last() != Some(&top) {
                        cuts.push(top);
                    }
                } else {
                    check(safe(slot, class, &valid))?;
                    cuts.push(slot);
                }
            }
            let mut old = (BTreeSet::new(), BTreeSet::new());
            for &cut in &cuts {
                take_removed(cut, p, &mut old.0, &mut old.1)?;
            }
            if desired.is_empty() && vacated(timing, root, p, &cuts, &old.1)? {
                let whole = timing
                    .ancestors()
                    .find(|n| n.has_tag_name((MC, "AlternateContent")))
                    .unwrap_or(timing);
                edits.replace(whole.range(), String::new());
                return Ok(());
            }
            for &cut in &cuts {
                edits.replace(cut.range(), String::new());
            }
            let (main, branches) =
                groups.split_at(groups.partition_point(|group| !interactive(&group[0].start)));
            let mut tail = String::new();
            if !main.is_empty() {
                let kept = root
                    .children()
                    .filter(|n| n.has_tag_name((p, "seq")) && !cuts.contains(n))
                    .filter_map(|n| child(n, p, "cTn").transpose())
                    .find(|n| {
                        n.as_ref()
                            .map_or(true, |n| n.attribute("nodeType") == Some("mainSeq"))
                    })
                    .transpose()?;
                if let Some(time) = kept {
                    let list = required(time, p, "childTnLst")?;
                    let body = steps(&mut writer, model, main, main_id(time, p)?)?;
                    if let Some(cut) = cuts.iter().find(|n| n.parent_element() == Some(list)) {
                        edits.replace(cut.range().start..cut.range().start, body);
                    } else {
                        edits.append(list, body)?;
                    }
                } else {
                    let id = writer.id()?;
                    let body = steps(&mut writer, model, main, Some(id))?;
                    let body = writer.main(id, &body);
                    if let Some(first) = root.children().find(Node::is_element) {
                        edits.replace(first.range().start..first.range().start, body);
                    } else {
                        tail = body;
                    }
                }
            }
            push(&mut tail, &steps(&mut writer, model, branches, None)?)?;
            if !tail.is_empty() {
                if let Some(media) = root
                    .children()
                    .find(|n| n.has_tag_name((p, "video")) || n.has_tag_name((p, "audio")))
                {
                    let start = media.range().start;
                    edits.replace(start..start, tail);
                } else {
                    edits.append(root, tail)?;
                }
            }
        }
        for &cut in &cuts {
            take_removed(cut, p, &mut removed, &mut builds)?;
        }
        let cut_ids = cuts
            .iter()
            .map(|n| n.range().start)
            .collect::<BTreeSet<_>>();
        for link in timing.descendants().filter(|n| n.has_tag_name((p, "tn"))) {
            if removed.contains(&number::<u32>(
                link.attribute("val").ok_or(Error::Unrepresentable)?,
            )?) {
                check(link.ancestors().any(|n| cut_ids.contains(&n.range().start)))?;
            }
        }
    } else {
        check(scan.effects.is_empty())?;
        let content = sequences(&mut writer, model, desired)?;
        let value = root(class, writer.id()?, &content);
        if let Some(list) = child(timing, p, "tnLst")? {
            check(!list.children().any(|n| n.is_element()))?;
            edits.append(list, value)?;
        } else {
            let xml = format!(r#"<p:tnLst xmlns:p="{p}">{value}</p:tnLst>"#);
            if let Some(build) = child(timing, p, "bldLst")? {
                let at = build.range().start;
                edits.replace(at..at, xml);
            } else {
                edits.append(timing, xml)?;
            }
        }
    }
    if let Some(list) = child(timing, p, "bldLst")? {
        for item in list.children().filter(|n| n.has_tag_name((p, "bldP"))) {
            if let (Some(shape), Some(group)) = (item.attribute("spid"), item.attribute("grpId"))
                && builds.contains(&(number(shape)?, number(group)?))
            {
                check(safe(item, class, &valid))?;
                edits.replace(item.range(), String::new());
            }
        }
        if !writer.builds.is_empty() {
            edits.append(list, writer.builds)?;
        }
    } else if !writer.builds.is_empty() {
        edits.append(
            timing,
            format!(r#"<p:bldLst xmlns:p="{p}">{}</p:bldLst>"#, writer.builds),
        )?;
    }
    Ok(())
}

fn create(
    model: &Model,
    class: Conformance,
    targets: BTreeMap<u32, ObjectId>,
    page: Node<'_, '_>,
    desired: &[EffectNode],
    edits: &mut Edits,
) -> Result<()> {
    if desired.is_empty() {
        return Ok(());
    }
    let p = class.presentation();
    let mut writer = Writer::new(page, class, targets)?;
    let id = writer.id()?;
    let body = root(class, id, &sequences(&mut writer, model, desired)?);
    let builds = if writer.builds.is_empty() {
        String::new()
    } else {
        format!("<p:bldLst>{}</p:bldLst>", writer.builds)
    };
    let xml = format!(r#"<p:timing xmlns:p="{p}"><p:tnLst>{body}</p:tnLst>{builds}</p:timing>"#);
    if let Some(ext) = child(page, p, "extLst")? {
        let at = ext.range().start;
        edits.replace(at..at, xml);
    } else {
        edits.append(page, xml)?;
    }
    Ok(())
}

pub(in crate::slides) fn fallback(timing: Node<'_, '_>, p: &str) -> Result<String> {
    let mut edits = Edits::default();
    let mut removed = BTreeSet::new();
    let mut builds = BTreeSet::new();
    for seq in timing.descendants().filter(|n| n.has_tag_name((p, "seq"))) {
        if seq.descendants().any(|n| n.has_tag_name((P14, "bmkTgt"))) {
            check(required(seq, p, "cTn")?.attribute("nodeType") == Some("interactiveSeq"))?;
            take_removed(seq, p, &mut removed, &mut builds)?;
            edits.replace(seq.range(), String::new());
        }
    }
    if let Some(list) = child(timing, p, "bldLst")? {
        for node in list.children().filter(|n| n.has_tag_name((p, "bldP"))) {
            if let (Some(a), Some(b)) = (node.attribute("spid"), node.attribute("grpId"))
                && builds.contains(&(number(a)?, number(b)?))
            {
                edits.replace(node.range(), String::new());
            }
        }
    }
    edits.apply_node(timing)
}

pub(in crate::slides) fn sync(source: String, p: &str) -> Result<String> {
    let doc = parse(&source)?;
    let Some(node) = timing(doc.root_element(), p)? else {
        return Ok(source);
    };
    let choice = node
        .parent_element()
        .filter(|n| n.has_tag_name((MC, "Choice")));
    let mut edits = Edits::default();
    if let Some(choice) = choice {
        let wrapper = choice.parent_element().ok_or(Error::Unrepresentable)?;
        let backup = required(required(wrapper, MC, "Fallback")?, p, "timing")?;
        edits.replace(backup.range(), fallback(node, p)?);
    } else if node.descendants().any(|n| n.has_tag_name((P14, "bmkTgt"))) {
        let actual = &source[node.range()];
        let backup = fallback(node, p)?;
        edits.replace(node.range(),format!(r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:p14="{P14}"><mc:Choice Requires="p14">{actual}</mc:Choice><mc:Fallback>{backup}</mc:Fallback></mc:AlternateContent>"#));
    } else {
        return Ok(source);
    }
    edits.apply(&source)
}

fn update(out: &mut Parts, before: &Model, after: &Model, strip: bool) -> Result<()> {
    let model = if strip { before } else { after };
    let changed = common::affected(before, after, strip)?;
    if changed.is_empty() {
        return Ok(());
    }
    let pages = model.page_objects()?;
    let book = Opc::open(out)?;
    let class = book.class;
    let p = class.presentation();
    let names = paths(&book)?;
    check(names.len() == model.slides().len())?;
    for (&page, path) in model.slides().iter().zip(names) {
        if !changed.contains(&page) {
            continue;
        }
        let desired = if strip {
            Vec::new()
        } else {
            ordered(model, model.slide_animations(page)?)?
        };
        let desired = desired.as_slice();
        let book = Opc::open(out)?;
        let doc = parse(book.xml(&path)?)?;
        let slide = doc.root_element();
        let targets = shapes(&book, &path, slide, model, &pages[&page])?;
        let mut edits = Edits::default();
        if let Some(time) = timing(slide, p)? {
            let scan = decode::scan(time, class, &targets, model, page)?;
            if scan.effects.iter().map(|(_, effect)| effect).eq(desired) {
                continue;
            }
            if let Some(alt) = time
                .parent_element()
                .and_then(|n| n.parent_element())
                .filter(|n| n.has_tag_name((MC, "AlternateContent")))
            {
                let backup = required(required(alt, MC, "Fallback")?, p, "timing")?;
                check(
                    time.parent_element()
                        .is_some_and(|n| n.has_tag_name((MC, "Choice")))
                        && fallback(time, p)? == doc.input_text()[backup.range()],
                )?;
            }
            rewrite(model, time, class, targets, scan, desired, &mut edits)?;
        } else {
            create(model, class, targets, slide, desired, &mut edits)?;
        }
        let result = sync(edits.apply(doc.input_text())?, p)?;
        let saved = parse(&result)?;
        let slide = saved.root_element();
        if let Some(time) = timing(slide, p)? {
            let targets = shapes(&book, &path, slide, model, &pages[&page])?;
            let actual = decode::scan(time, class, &targets, model, page)?;
            check(actual.effects.iter().map(|(_, e)| e).eq(desired))?;
        } else {
            check(desired.is_empty())?;
        }
        out.set(&path, result)?;
    }
    Ok(())
}

pub(crate) fn prepare(parts: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    update(parts, before, after, true)
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    update(out, before, after, false)
}
