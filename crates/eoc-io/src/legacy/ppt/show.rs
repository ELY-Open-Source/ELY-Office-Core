//! MS-PPT §§2.6.1, 2.6.6, 2.6.8–2.6.10, 2.10.16–2.10.20 and 2.13.13–2.13.15.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    AnimationDirection, Location, ObjectId, PageMove, RevealPattern, ShowAction, ShowKind,
    ShowPages, ShowSetup, SlideId, SlideNavigation, SlideTransition, TransitionEffect,
    TransitionSpeed,
};

use super::records::{Directory, Record, u16_at, u32_at, unicode};
use super::{ConversionEffect, ConversionSubject, DOCUMENT, Error, Result, Work, unique};
use Error::InvalidPackage as Invalid;

const LATEST_ADVANCE_MS: u32 = 86_399_000;

/// MS-PPT §2.6.6. Random effects and those that PowerPoint turns in space stay unknown.
fn effect(kind: u8, direction: u8) -> TransitionEffect {
    use AnimationDirection::*;
    use TransitionEffect::{Move, Reveal};
    const WAYS: [AnimationDirection; 8] =
        [Left, Up, Right, Down, UpLeft, UpRight, DownLeft, DownRight];
    let way = WAYS.get(usize::from(direction)).copied();
    let side = way.filter(|_| direction < 4);
    let found = match (kind, direction) {
        (0, 0) | (255, _) => Some(TransitionEffect::None),
        (0, 1) => Some(TransitionEffect::CutThroughBlack),
        (4, _) => way.map(|way| Move(PageMove::Cover, way)),
        (5, _) => Some(TransitionEffect::Dissolve),
        (6, _) => Some(TransitionEffect::FadeThroughBlack),
        (7, _) => way.map(|way| Move(PageMove::Uncover, way)),
        (8, 0 | 1) => Some(Reveal(RevealPattern::RandomBars {
            vertical: direction == 1,
        })),
        (9, 4..) => way.map(|corner| Reveal(RevealPattern::Strips(corner))),
        // A wipe is named after the way it runs, and the pattern after the edge where it begins.
        (10, 0) => Some(Reveal(RevealPattern::Wipe(Right))),
        (10, 1) => Some(Reveal(RevealPattern::Wipe(Down))),
        (10, 2) => Some(Reveal(RevealPattern::Wipe(Left))),
        (10, 3) => Some(Reveal(RevealPattern::Wipe(Up))),
        (11, 0 | 1) => Some(Reveal(RevealPattern::Box {
            out: direction == 0,
        })),
        (13, 0..4) => Some(Reveal(RevealPattern::Barn {
            vertical: direction >= 2,
            out: direction.is_multiple_of(2),
        })),
        (17, _) => Some(Reveal(RevealPattern::Diamond { out: true })),
        (18, _) => Some(Reveal(RevealPattern::Plus { out: true })),
        (19, _) => Some(Reveal(RevealPattern::Wedge)),
        (20, _) => side.map(|way| Move(PageMove::Push, way)),
        (23, _) => Some(TransitionEffect::FadeSmoothly),
        (26, spokes) => {
            let spokes = u32::from(spokes);
            let known = RevealPattern::SPOKES.contains(&spokes);
            known.then_some(Reveal(RevealPattern::Wheel { spokes }))
        }
        (27, _) => Some(Reveal(RevealPattern::Circle { out: true })),
        _ => Option::None,
    };
    found.unwrap_or(TransitionEffect::Unknown)
}

pub(super) fn transition(rec: Record<'_>, slide: bool, work: &mut Work) -> Result<SlideTransition> {
    use TransitionEffect::*;
    let b = rec.body;
    let flags = u16_at(b, 10)?;
    let effect = effect(b[9], b[8]).preset();
    let lost = !slide || effect == Unknown;
    work.mark(
        rec,
        if lost {
            ConversionEffect::Discard
        } else {
            ConversionEffect::Rewrite
        },
    )?;
    if flags & 0x150 != 0 && work.report {
        work.note(
            ConversionSubject::Markup {
                part: DOCUMENT.into(),
                bytes: rec.offset + 12..rec.offset + 16,
                name: "soundIdRef".into(),
            },
            ConversionEffect::Discard,
        )?;
    }
    let (speed, duration_ms) = match b[12] {
        _ if matches!(effect, None | Unknown) => (Option::None, Option::None),
        0 => (Some(TransitionSpeed::Slow), Some(750)),
        1 => (Some(TransitionSpeed::Medium), Some(500)),
        2 => (Some(TransitionSpeed::Fast), Some(250)),
        _ => return Err(Invalid),
    };
    let advance_after_ms = if flags & 0x400 != 0 {
        let wait = u32_at(b, 0)?;
        if wait > LATEST_ADVANCE_MS {
            return Err(Invalid);
        }
        Some(wait)
    } else {
        Option::None
    };
    Ok(SlideTransition {
        effect,
        duration_ms,
        speed,
        advance_click: (flags & 1 == 0).then_some(false),
        advance_after_ms,
    })
}

#[derive(Clone)]
enum Target {
    Show(ShowAction),
    Named { name: Option<String>, returns: bool },
    Slide,
}

#[derive(Clone)]
pub(super) struct Click {
    target: Target,
    link: u32,
    bytes: Range<usize>,
}

fn relative(link: u8) -> Option<ShowAction> {
    Some(match link {
        0 => ShowAction::Next,
        1 => ShowAction::Previous,
        2 => ShowAction::First,
        3 => ShowAction::Last,
        _ => return None,
    })
}

impl Click {
    pub(super) fn parse(rec: Record<'_>, work: &mut Work) -> Result<Option<Self>> {
        rec.header(15, 0)?;
        let mut atom = None;
        let mut name = None;
        for child in rec.children() {
            work.count()?;
            let child = child?;
            match child.kind {
                0xff3 => {
                    child.fixed(0, 16)?;
                    unique(&mut atom, child)?;
                }
                0xfba => {
                    child.header(0, 2)?;
                    work.charge(child.body.len())?;
                    unique(&mut name, unicode(child.body)?)?;
                }
                _ => work.discard(child)?,
            }
        }
        let b = atom.ok_or(Invalid)?.body;
        let target = match (b[8], b[10], b[12]) {
            (3, 1, _) => Some(Target::Show(ShowAction::Next)),
            (3, 2, _) => Some(Target::Show(ShowAction::Previous)),
            (3, 3, _) => Some(Target::Show(ShowAction::First)),
            (3, 4, _) => Some(Target::Show(ShowAction::Last)),
            (3, 5, _) => Some(Target::Show(ShowAction::LastViewed)),
            (3, 6, _) => Some(Target::Show(ShowAction::End)),
            (3 | 4, _, 7) => Some(Target::Slide),
            (4, _, link @ 0..=3) => relative(link).map(Target::Show),
            (7, _, _) | (4, _, 6) => Some(Target::Named {
                name,
                returns: b[8] == 7 && b[11] & 4 != 0,
            }),
            _ => None,
        };
        if u32_at(b, 0)? != 0 && work.report {
            work.note(
                ConversionSubject::Markup {
                    part: DOCUMENT.into(),
                    bytes: rec.offset + 16..rec.offset + 20,
                    name: "soundIdRef".into(),
                },
                ConversionEffect::Discard,
            )?;
        }
        let Some(target) = target else {
            work.discard(rec)?;
            return Ok(None);
        };
        work.mark(rec, ConversionEffect::Rewrite)?;
        Ok(Some(Self {
            target,
            link: u32_at(b, 4)?,
            bytes: rec.offset..rec.end(),
        }))
    }
}

/// A click container never starts at another offset, so its header is a cheap filter.
pub(super) fn interactive(document: &[u8]) -> bool {
    document.windows(4).any(|w| w == [15, 0, 0xf2, 0x0f])
}

struct Hyperlink<'a> {
    id: u32,
    file: bool,
    location: Option<&'a [u8]>,
}

fn hyperlink<'a>(rec: Record<'a>) -> Result<Hyperlink<'a>> {
    rec.header(15, 0)?;
    let mut id = None;
    let mut file = false;
    let mut location = None;
    for child in rec.children() {
        let child = child?;
        match (child.kind, child.instance) {
            (0xfd3, _) => {
                child.fixed(0, 4)?;
                unique(&mut id, u32_at(child.body, 0)?)?;
            }
            (0xfba, 1) => file = !child.body.is_empty(),
            (0xfba, 3) => unique(&mut location, child.body)?,
            _ => {}
        }
    }
    Ok(Hyperlink {
        id: id.ok_or(Invalid)?,
        file,
        location,
    })
}

pub(super) fn mark_links(list: Record<'_>, work: &mut Work) -> Result<()> {
    list.header(15, 0)?;
    for child in list.children() {
        work.count()?;
        let child = child?;
        match child.kind {
            0x40a => {}
            0xfd7 if !hyperlink(child)?.file => work.mark(child, ConversionEffect::Rewrite)?,
            _ => work.discard(child)?,
        }
    }
    Ok(())
}

pub(super) fn bind(
    directory: &Directory<'_>,
    clicks: Vec<(usize, Click)>,
    objects: &[ObjectId],
    slides: &BTreeMap<u32, SlideId>,
    nav: &mut SlideNavigation,
) -> Result<()> {
    let mut locations = BTreeMap::new();
    for list in directory.get(1)?.children() {
        let list = list?;
        if list.kind != 0x409 {
            continue;
        }
        for child in list.children() {
            let child = child?;
            if child.kind == 0xfd7 {
                let link = hyperlink(child)?;
                if let (false, Some(text)) = (link.file, link.location) {
                    locations.insert(link.id, unicode(text)?);
                }
            }
        }
    }
    for (index, click) in clicks {
        let id = *objects.get(index).ok_or(Error::InvalidRange)?;
        let location = locations.get(&click.link);
        let bound = match click.target {
            Target::Show(action) => {
                nav.actions.insert(id, action);
                true
            }
            Target::Named { name, returns } => {
                let name = name.or_else(|| location.cloned()).unwrap_or_default();
                let known = nav.shows.iter().any(|show| show.name == name);
                if known {
                    nav.actions.insert(id, ShowAction::Custom { name, returns });
                }
                known
            }
            // The location reads "slide identifier,slide number,title".
            Target::Slide => {
                let page = location
                    .and_then(|text| text.split(',').next())
                    .and_then(|key| key.trim().parse().ok())
                    .and_then(|key: u32| slides.get(&key));
                if let Some(&page) = page {
                    nav.links.insert(id, page);
                }
                page.is_some()
            }
        };
        if !bound {
            nav.invalid.push(Location::Source {
                part: DOCUMENT.into(),
                bytes: click.bytes,
                object: Some(id),
            });
        }
    }
    Ok(())
}

pub(super) fn setup(
    directory: &Directory<'_>,
    count: usize,
    nav: &mut SlideNavigation,
) -> Result<()> {
    let mut found = None;
    for child in directory.get(1)?.children() {
        let child = child?;
        if child.kind == 0x401 {
            unique(&mut found, child)?;
        }
    }
    let Some(rec) = found else {
        return Ok(());
    };
    rec.fixed(1, 80)?;
    let b = rec.body;
    let flags = u16_at(b, 76)?;
    let on = |bit: u16| flags & bit != 0;
    let pages = if on(4) {
        let (first, last) = (u16_at(b, 8)?, u16_at(b, 10)?);
        (first > 0 && first <= last && usize::from(last) <= count).then_some(ShowPages::Range {
            first: first.into(),
            last: Some(last.into()),
        })
    } else if on(8) {
        let raw = &b[12..76];
        let end = raw
            .as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [0, 0])
            .map_or(raw.len(), |at| at * 2);
        let name = unicode(&raw[..end])?;
        nav.shows
            .iter()
            .any(|show| show.name == name)
            .then_some(ShowPages::Custom(name))
    } else {
        Some(ShowPages::All)
    };
    if pages.is_none() {
        nav.invalid.push(Location::Source {
            part: DOCUMENT.into(),
            bytes: rec.offset..rec.end(),
            object: None,
        });
    }
    let kind = match (on(16), on(32)) {
        (true, true) => return Err(Invalid),
        (true, false) => ShowKind::Window {
            scrollbar: !on(256),
        },
        (false, true) => ShowKind::Kiosk {
            restart_ms: u32::try_from(u32_at(b, 4)? as i32).map_err(|_| Invalid)?,
        },
        (false, false) => ShowKind::Presenter,
    };
    nav.setup = ShowSetup {
        kind,
        pages: pages.unwrap_or_default(),
        repeat: on(128),
        pause_ms: 0,
        timings: on(1),
        animations: !on(2),
        narration: !on(64),
    };
    Ok(())
}
