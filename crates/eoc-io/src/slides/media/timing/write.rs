use super::*;

fn count(track: MediaTrack) -> u32 {
    match track {
        MediaTrack::Across(n) => n,
        _ => 1,
    }
}

fn repeat(m: &SlideMedia) -> &'static str {
    if m.loop_playback {
        "indefinite"
    } else {
        "1000"
    }
}

fn fill(m: &SlideMedia) -> &'static str {
    if m.rewind { "remove" } else { "hold" }
}

fn playback(class: Conformance, id: u32, spid: u32, m: &SlideMedia) -> String {
    let p = class.presentation();
    let tag = match m.kind {
        MediaKind::Audio => "audio",
        MediaKind::Video => "video",
    };
    let setting = match m.kind {
        MediaKind::Audio => format!(r#"isNarration="{}""#, m.track == MediaTrack::Narration),
        MediaKind::Video => format!(r#"fullScrn="{}""#, m.full_screen),
    };
    let vol = measure(class, m.volume);
    let slides = count(m.track);
    let mute = m.mute;
    let show = !m.hide_when_idle;
    let repeat = repeat(m);
    let fill = fill(m);
    format!(
        r#"<p:{tag} xmlns:p="{p}" {setting}><p:cMediaNode vol="{vol}" numSld="{slides}" mute="{mute}" showWhenStopped="{show}"><p:cTn id="{id}" fill="{fill}" repeatCount="{repeat}" display="0"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cMediaNode></p:{tag}>"#
    )
}

fn patch(
    class: Conformance,
    node: Node<'_, '_>,
    old: &SlideMedia,
    new: &SlideMedia,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let props = required(node, p, "cMediaNode")?;
    let time = required(props, p, "cTn")?;
    if old.volume != new.volume {
        set_attribute(props, "vol", &measure(class, new.volume), edits)?;
    }
    if count(old.track) != count(new.track) {
        set_attribute(props, "numSld", &count(new.track).to_string(), edits)?;
    }
    if old.loop_playback != new.loop_playback {
        set_attribute(time, "repeatCount", repeat(new), edits)?;
    }
    if old.rewind != new.rewind {
        set_attribute(time, "fill", fill(new), edits)?;
    }
    for (n, key, a, b) in [
        (node, "fullScrn", old.full_screen, new.full_screen),
        (
            node,
            "isNarration",
            old.track == MediaTrack::Narration,
            new.track == MediaTrack::Narration,
        ),
        (props, "mute", old.mute, new.mute),
        (
            props,
            "showWhenStopped",
            !old.hide_when_idle,
            !new.hide_when_idle,
        ),
    ] {
        if a != b {
            set_attribute(n, key, if b { "1" } else { "0" }, edits)?;
        }
    }
    Ok(())
}

fn slot<'a, 'i>(call: Node<'a, 'i>, p: &str) -> Result<Node<'a, 'i>> {
    for node in call
        .ancestors()
        .take_while(|n| !n.has_tag_name((p, "timing")))
    {
        if node.has_tag_name((p, "seq"))
            && attr(required(node, p, "cTn")?, "nodeType") == Some("interactiveSeq")
        {
            return Ok(node);
        }
        if node.parent_element().is_some_and(|n| {
            n.has_tag_name((p, "childTnLst"))
                && n.parent_element()
                    .is_some_and(|parent| attr(parent, "nodeType") == Some("mainSeq"))
        }) {
            return Ok(node);
        }
    }
    Err(Error::Unrepresentable)
}

fn removable(node: Node<'_, '_>, id: u32, p: &str) -> Result<BTreeSet<u32>> {
    let mut removed = BTreeSet::new();
    let mut count = 0;
    for n in node.descendants() {
        if n.is_text() && n.text().is_none_or(|s| s.trim().is_empty()) {
            continue;
        }
        check(
            n.tag_name().namespace() == Some(p)
                && matches!(
                    n.tag_name().name(),
                    "seq"
                        | "par"
                        | "cTn"
                        | "stCondLst"
                        | "cond"
                        | "tgtEl"
                        | "spTgt"
                        | "childTnLst"
                        | "cmd"
                        | "cBhvr"
                        | "endSync"
                        | "rtn"
                        | "nextCondLst"
                        | "prevCondLst"
                        | "audio"
                        | "video"
                        | "cMediaNode"
                ),
        )?;
        check(n.attributes().all(|a| {
            a.namespace().is_none()
                && matches!(
                    a.name(),
                    "concurrent"
                        | "nextAc"
                        | "id"
                        | "dur"
                        | "restart"
                        | "fill"
                        | "nodeType"
                        | "delay"
                        | "evt"
                        | "spid"
                        | "val"
                        | "presetClass"
                        | "presetID"
                        | "presetSubtype"
                        | "type"
                        | "cmd"
                        | "evtFilter"
                        | "vol"
                        | "mute"
                        | "numSld"
                        | "showWhenStopped"
                        | "isNarration"
                        | "fullScrn"
                        | "repeatCount"
                        | "display"
                )
        }))?;
        if n.has_tag_name((p, "spTgt")) {
            check(attr(n, "spid").and_then(|v| v.parse().ok()) == Some(id))?;
        }
        if n.has_tag_name((p, "cmd")) {
            count += 1;
        }
        if n.has_tag_name((p, "cTn")) {
            removed.insert(number(attr(n, "id").ok_or(Error::Unrepresentable)?)?);
            check(attr(n, "presetClass").is_none_or(|v| v == "mediacall"))?;
        }
    }
    check(count <= 1)?;
    Ok(removed)
}

#[derive(Default)]
struct Additions {
    main: String,
    interactive: String,
    media: String,
}

impl<'a, 'i> Timeline<'a, 'i> {
    fn fresh(&mut self) -> Result<u32> {
        self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        Ok(self.next)
    }

    fn command(&mut self, spid: u32, start: MediaStart, add: &mut Additions) -> Result<()> {
        let p = self.class.presentation();
        let outer = self.fresh()?;
        let time = self.fresh()?;
        let behavior = self.fresh()?;
        let (cmd, preset) = if start == MediaStart::OnClick {
            ("togglePause", 2)
        } else {
            ("playFrom(0.0)", 1)
        };
        let target = format!(r#"<p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl>"#);
        let (delay, mode) = match start {
            MediaStart::InSequence => ("indefinite", "clickEffect"),
            MediaStart::Automatic => ("0", "withEffect"),
            MediaStart::OnClick => ("0", "clickEffect"),
        };
        let group = format!(
            r#"<p:par xmlns:p="{p}"><p:cTn id="{outer}" fill="hold"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="{time}" presetClass="mediacall" presetID="{preset}" presetSubtype="0" nodeType="{mode}" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:cmd type="call" cmd="{cmd}"><p:cBhvr><p:cTn id="{behavior}" dur="1" fill="hold"/>{target}</p:cBhvr></p:cmd></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>"#
        );
        if start == MediaStart::OnClick {
            let id = self.fresh()?;
            add.interactive.push_str(&format!(r#"<p:seq xmlns:p="{p}" concurrent="1" nextAc="seek"><p:cTn id="{id}" restart="whenNotActive" fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst><p:cond evt="onClick" delay="0">{target}</p:cond></p:stCondLst><p:childTnLst>{group}</p:childTnLst></p:cTn><p:nextCondLst><p:cond evt="onClick" delay="0">{target}</p:cond></p:nextCondLst></p:seq>"#));
        } else {
            add.main.push_str(&group);
        }
        Ok(())
    }

    fn root_list(&self) -> Result<Option<Node<'a, 'i>>> {
        let p = self.class.presentation();
        let Some(timing) = self.timing else {
            return Ok(None);
        };
        let Some(list) = child(timing, p, "tnLst")? else {
            return Ok(None);
        };
        let par = required(list, p, "par")?;
        let root = required(par, p, "cTn")?;
        check(attr(root, "nodeType") == Some("tmRoot"))?;
        Ok(Some(required(root, p, "childTnLst")?))
    }

    fn append(&mut self, add: Additions, edits: &mut Edits) -> Result<()> {
        if add.main.is_empty() && add.interactive.is_empty() && add.media.is_empty() {
            return Ok(());
        }
        let p = self.class.presentation();
        let root = self.root_list()?;
        let mut tail = String::new();
        if !add.main.is_empty() {
            let main = root
                .into_iter()
                .flat_map(|n| n.children())
                .filter(|n| n.has_tag_name((p, "seq")))
                .filter_map(|n| {
                    n.children().find(|t| {
                        t.has_tag_name((p, "cTn")) && attr(*t, "nodeType") == Some("mainSeq")
                    })
                })
                .next_back();
            if let Some(time) = main {
                edits.append(required(time, p, "childTnLst")?, add.main)?;
            } else {
                let id = self.fresh()?;
                let body = add.main;
                tail.push_str(&format!(r#"<p:seq xmlns:p="{p}" concurrent="1" nextAc="seek"><p:cTn id="{id}" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{body}</p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq>"#));
            }
        }
        tail.push_str(&add.interactive);
        if let Some(list) = root {
            if !tail.is_empty()
                && let Some(first) = list
                    .children()
                    .find(|n| n.has_tag_name((p, "audio")) || n.has_tag_name((p, "video")))
            {
                edits.replace(
                    first.range().start..first.range().start,
                    std::mem::take(&mut tail),
                );
            }
            tail.push_str(&add.media);
            if !tail.is_empty() {
                edits.append(list, tail)?;
            }
            return Ok(());
        }
        tail.push_str(&add.media);
        let id = self.fresh()?;
        let body = format!(
            r#"<p:tnLst xmlns:p="{p}"><p:par><p:cTn id="{id}" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>{tail}</p:childTnLst></p:cTn></p:par></p:tnLst>"#
        );
        if let Some(timing) = self.timing {
            if let Some(build) = child(timing, p, "bldLst")? {
                edits.replace(build.range().start..build.range().start, body);
            } else {
                edits.append(timing, body)?;
            }
        } else {
            let xml = format!(r#"<p:timing xmlns:p="{p}">{body}</p:timing>"#);
            if let Some(list) = child(self.root, p, "extLst")? {
                edits.replace(list.range().start..list.range().start, xml);
            } else {
                edits.append(self.root, xml)?;
            }
        }
        Ok(())
    }

    pub(in crate::slides::media) fn write(
        mut self,
        changes: &[(u32, Option<&SlideMedia>, Option<&SlideMedia>)],
        edits: &mut Edits,
    ) -> Result<()> {
        let p = self.class.presentation();
        let mut add = Additions::default();
        let mut removed = BTreeSet::new();
        for &(spid, old, new) in changes {
            let nodes = self.entries.remove(&spid).unwrap_or_default();
            check(
                nodes.media.len() <= 1
                    && (old.is_some() || nodes.media.is_empty() && nodes.calls.is_empty()),
            )?;
            if old.map(|m| m.start) != new.map(|m| m.start) {
                check(nodes.calls.len() <= 1)?;
                if let Some((_, cmd)) = nodes.calls.first() {
                    let fragment = slot(*cmd, p)?;
                    removed.extend(removable(fragment, spid, p)?);
                    edits.replace(fragment.range(), String::new());
                }
                if let Some(new) = new {
                    self.command(spid, new.start, &mut add)?;
                }
            }
            let playback_node = nodes.media.first().copied();
            if let (Some(node), Some(old), Some(new)) = (playback_node, old, new)
                && old.kind == new.kind
            {
                patch(self.class, node, old, new, edits)?;
                if old.start != new.start && nodes.calls.is_empty() {
                    let time = required(required(node, p, "cMediaNode")?, p, "cTn")?;
                    if let Some(list) = child(time, p, "stCondLst")? {
                        check(
                            list.children().filter(Node::is_element).count() == 1
                                && list.descendants().all(|n| {
                                    !n.is_element() || n.tag_name().namespace() == Some(p)
                                }),
                        )?;
                        edits.set_inner(
                            list,
                            format!(r#"<p:cond xmlns:p="{p}" delay="indefinite"/>"#),
                        )?;
                    }
                }
            } else {
                if let Some(node) = playback_node {
                    removed.extend(removable(node, spid, p)?);
                    edits.replace(node.range(), String::new());
                }
                if let Some(new) = new {
                    add.media
                        .push_str(&playback(self.class, self.fresh()?, spid, new));
                }
            }
        }
        if !removed.is_empty()
            && let Some(timing) = self.timing
        {
            for node in timing.descendants().filter(|n| n.has_tag_name((p, "tn"))) {
                check(!removed.contains(&number::<u32>(
                    attr(node, "val").ok_or(Error::Unrepresentable)?,
                )?))?;
            }
        }
        self.append(add, edits)
    }
}
