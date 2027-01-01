use super::*;
use crate::slides::animation::calls;

mod write;

#[derive(Default)]
struct Nodes<'a, 'i> {
    media: Vec<Node<'a, 'i>>,
    /// The sequences that play or pause the clip when it is clicked.
    controls: Vec<Node<'a, 'i>>,
}

pub(super) struct Timeline<'a, 'i> {
    root: Node<'a, 'i>,
    class: Conformance,
    timing: Option<Node<'a, 'i>>,
    entries: BTreeMap<u32, Nodes<'a, 'i>>,
    next: u32,
}

fn target(node: Node<'_, '_>, p: &str) -> Result<Option<u32>> {
    let Some(t) = child(node, p, "tgtEl")? else {
        return Ok(None);
    };
    child(t, p, "spTgt")?
        .and_then(|n| attr(n, "spid"))
        .map(number)
        .transpose()
}

impl<'a, 'i> Timeline<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>, class: Conformance) -> Result<Self> {
        let p = class.presentation();
        let timing = super::super::animation::timing(root, p)?;
        let mut entries = BTreeMap::<u32, Nodes<'a, 'i>>::new();
        let mut next = 0;
        if let Some(times) = timing {
            for node in times.descendants().filter(|n| {
                n.tag_name().namespace() == Some(p) && xml::selected(*n) == xml::selected(times)
            }) {
                match node.tag_name().name() {
                    "cTn" => {
                        if let Some(id) = attr(node, "id").and_then(|s| s.parse::<u32>().ok()) {
                            next = next.max(id);
                        }
                    }
                    "video" | "audio" => {
                        if let Some(c) = child(node, p, "cMediaNode")?
                            && let Some(id) = target(c, p)?
                        {
                            entries.entry(id).or_default().media.push(node);
                        }
                    }
                    "seq" => {
                        if let Some(id) = calls::control(node, p) {
                            entries.entry(id).or_default().controls.push(node);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(Self {
            root,
            class,
            timing,
            entries,
            next,
        })
    }

    pub(super) fn kind(&self, id: u32) -> Option<MediaKind> {
        let n = self.entries.get(&id)?.media.first()?;
        Some(if n.tag_name().name() == "video" {
            MediaKind::Video
        } else {
            MediaKind::Audio
        })
    }

    pub(super) fn read(&self, id: u32, media: &mut SlideMedia) -> Result<()> {
        let Some(nodes) = self.entries.get(&id) else {
            return Ok(());
        };
        let p = self.class.presentation();
        let Some(&node) = nodes.media.first() else {
            return Ok(());
        };
        check(nodes.media.len() == 1 && self.kind(id) == Some(media.kind))?;
        let props = required(node, p, "cMediaNode")?;
        // CT_TLCommonMediaNodeData defaults to 50% in both ECMA-376 schemas.
        media.volume = attr(props, "vol")
            .map(percentage)
            .transpose()?
            .unwrap_or(50_000);
        media.mute = flag(attr(props, "mute"))?;
        media.hide_when_idle =
            attr(props, "showWhenStopped").is_some() && !flag(attr(props, "showWhenStopped"))?;
        media.full_screen = flag(attr(node, "fullScrn"))?;
        let slides = attr(props, "numSld")
            .map(number::<u32>)
            .transpose()?
            .unwrap_or(1);
        if flag(attr(node, "isNarration"))? {
            check(slides <= 1)?;
            media.track = MediaTrack::Narration;
        } else if slides > 1 {
            media.track = MediaTrack::Across(slides);
        }
        let time = required(props, p, "cTn")?;
        media.rewind = attr(time, "fill") == Some("remove");
        media.loop_playback = attr(time, "repeatCount") == Some("indefinite");
        Ok(())
    }
}
