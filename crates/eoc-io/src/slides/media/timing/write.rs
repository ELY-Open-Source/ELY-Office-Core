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
    let slides = match count(m.track) {
        1 => String::new(),
        slides => format!(r#" numSld="{slides}""#),
    };
    let mute = m.mute;
    let show = !m.hide_when_idle;
    let repeat = repeat(m);
    let fill = fill(m);
    // PowerPoint 16.0.20625 ends a sound, but no film, when a page stops all sounds.
    let ending = match m.kind {
        MediaKind::Audio => {
            r#"<p:endCondLst><p:cond evt="onStopAudio" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:endCondLst>"#
        }
        MediaKind::Video => "",
    };
    format!(
        r#"<p:{tag} xmlns:p="{p}" {setting}><p:cMediaNode vol="{vol}"{slides} mute="{mute}" showWhenStopped="{show}"><p:cTn id="{id}" fill="{fill}" repeatCount="{repeat}" display="0"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst>{ending}</p:cTn><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cMediaNode></p:{tag}>"#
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
                        | "sldTgt"
                        | "endCondLst"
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
    controls: String,
    media: String,
}

impl<'a, 'i> Timeline<'a, 'i> {
    fn fresh(&mut self) -> Result<u32> {
        self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        Ok(self.next)
    }

    fn control(&mut self, spid: u32) -> Result<String> {
        let p = self.class.presentation();
        let target = format!(r#"<p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl>"#);
        let now = r#"<p:stCondLst><p:cond delay="0"/></p:stCondLst>"#;
        let seq = self.fresh()?;
        let step = self.fresh()?;
        let block = self.fresh()?;
        let effect = self.fresh()?;
        let behavior = self.fresh()?;
        Ok(format!(
            r#"<p:seq xmlns:p="{p}" concurrent="1" nextAc="seek"><p:cTn id="{seq}" restart="whenNotActive" fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst><p:cond evt="onClick" delay="0">{target}</p:cond></p:stCondLst><p:endSync evt="end" delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst><p:par><p:cTn id="{step}" fill="hold">{now}<p:childTnLst><p:par><p:cTn id="{block}" fill="hold">{now}<p:childTnLst><p:par><p:cTn id="{effect}" presetID="2" presetClass="mediacall" presetSubtype="0" fill="hold" nodeType="clickEffect">{now}<p:childTnLst><p:cmd type="call" cmd="togglePause"><p:cBhvr><p:cTn id="{behavior}" dur="1" fill="hold"/>{target}</p:cBhvr></p:cmd></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:nextCondLst><p:cond evt="onClick" delay="0">{target}</p:cond></p:nextCondLst></p:seq>"#
        ))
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
        if add.controls.is_empty() && add.media.is_empty() {
            return Ok(());
        }
        let p = self.class.presentation();
        let root = self.root_list()?;
        let mut tail = add.controls;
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
                    && (old.is_some() || nodes.media.is_empty() && nodes.controls.is_empty()),
            )?;
            if old.is_none() && new.is_some() {
                add.controls.push_str(&self.control(spid)?);
            }
            if new.is_none() {
                for control in nodes.controls {
                    removed.extend(removable(control, spid, p)?);
                    edits.replace(control.range(), String::new());
                }
            }
            let playback_node = nodes.media.first().copied();
            if let (Some(node), Some(old), Some(new)) = (playback_node, old, new)
                && old.kind == new.kind
            {
                patch(self.class, node, old, new, edits)?;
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
