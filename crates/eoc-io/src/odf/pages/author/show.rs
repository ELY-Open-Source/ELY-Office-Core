//! ODF 1.4 Part 3 §§10.9.2, 10.9.4.7, 19.391, 19.397–19.400, 19.410, 19.417 and 19.423.
use super::*;
use crate::odf::slides::transition::duration;
use eoc_model::{Location, ShowAction, ShowKind, ShowPages, ShowSetup};

const DOM: &str = "http://www.w3.org/2001/xml-events";

const ACTIONS: [(&str, ShowAction); 6] = [
    ("next-page", ShowAction::Next),
    ("previous-page", ShowAction::Previous),
    ("first-page", ShowAction::First),
    ("last-page", ShowAction::Last),
    ("last-visited-page", ShowAction::LastViewed),
    ("stop", ShowAction::End),
];

pub(super) fn action(node: Node<'_, '_>) -> Option<ShowAction> {
    let name = node.attribute((PRESENTATION, "action"))?;
    ACTIONS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, action)| action.clone())
}

/// OpenDocument has no action that opens a custom show.
pub(super) fn listener(action: &ShowAction) -> Result<String> {
    let (name, _) = ACTIONS
        .iter()
        .find(|(_, value)| value == action)
        .ok_or(Error::Unrepresentable)?;
    Ok(format!(
        r#"<p:event-listener xmlns:p="{PRESENTATION}" xmlns:s="{SCRIPT}" xmlns:dom="{DOM}" s:event-name="dom:click" p:action="{name}"/>"#
    ))
}

pub(super) const SCRIPT: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";
const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";

pub(super) fn attach(frame: Node<'_, '_>, listener: String, edits: &mut Edits) -> Result<()> {
    if let Some(list) = unique(frame, OFFICE, "event-listeners")? {
        return edits.append(list, listener);
    }
    let xml = format!(r#"<o:event-listeners xmlns:o="{OFFICE}">{listener}</o:event-listeners>"#);
    let titles = |n: &Node<'_, '_>| n.has_tag_name((SVG, "title")) || n.has_tag_name((SVG, "desc"));
    // A frame keeps its title after the listeners. Every other shape keeps it before them.
    let at = if frame.has_tag_name((DRAW, "frame")) {
        frame
            .children()
            .find(|n| {
                titles(n)
                    || n.tag_name().namespace() == Some(DRAW)
                        && matches!(
                            n.tag_name().name(),
                            "glue-point" | "image-map" | "contour-polygon" | "contour-path"
                        )
            })
            .map(|n| n.range().start)
    } else {
        frame
            .children()
            .rfind(titles)
            .map(|n| n.range().end)
            .or_else(|| frame.first_child().map(|n| n.range().start))
    };
    match at {
        Some(at) => {
            edits.replace(at..at, xml);
            Ok(())
        }
        None => edits.append(frame, xml),
    }
}

fn flag(node: Node<'_, '_>, name: &str, default: bool) -> Result<bool> {
    match node.attribute((PRESENTATION, name)).map(str::trim) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(Error::InvalidXml),
    }
}

/// Also tells whether a named page, show or pause was unusable.
fn decode(
    node: Node<'_, '_>,
    pages: &[Node<'_, '_>],
    shows: &[CustomShow],
) -> Result<(ShowSetup, bool)> {
    let attr = |name: &str| {
        node.attribute((PRESENTATION, name))
            .filter(|s| !s.is_empty())
    };
    let mut lost = false;
    let selection = if let Some(name) = attr("start-page") {
        let mut hits = (1u32..)
            .zip(pages)
            .filter(|(_, page)| page.attribute((DRAW, "name")) == Some(name));
        match (hits.next(), hits.next()) {
            (Some((1, _)), None) => ShowPages::All,
            (Some((first, _)), None) => ShowPages::Range { first, last: None },
            _ => {
                lost = true;
                ShowPages::All
            }
        }
    } else if let Some(name) = attr("show") {
        if shows.iter().any(|show| show.name == name) {
            ShowPages::Custom(name.to_owned())
        } else {
            lost = true;
            ShowPages::All
        }
    } else {
        ShowPages::All
    };
    let repeat = flag(node, "endless", false)?;
    let pause_ms = match attr("pause").filter(|_| repeat) {
        Some(value) => duration(value).unwrap_or_else(|| {
            lost = true;
            0
        }),
        None => 0,
    };
    Ok((
        ShowSetup {
            kind: if flag(node, "full-screen", true)? {
                ShowKind::Presenter
            } else {
                ShowKind::Window { scrollbar: false }
            },
            pages: selection,
            repeat,
            pause_ms,
            timings: !flag(node, "force-manual", false)?,
            ..Default::default()
        },
        lost,
    ))
}

pub(super) fn read(
    settings: Node<'_, '_>,
    pages: &[Node<'_, '_>],
    nav: &mut SlideNavigation,
) -> Result<()> {
    let (setup, lost) = decode(settings, pages, &nav.shows)?;
    nav.setup = setup;
    if lost {
        nav.invalid.push(Location::Source {
            part: CONTENT.into(),
            bytes: settings.range(),
            object: None,
        });
    }
    Ok(())
}

fn first_page(model: &Model) -> Option<SlideId> {
    match model.show_setup().pages {
        ShowPages::Range { first, .. } => model.slides().get(first as usize - 1).copied(),
        _ => None,
    }
}

pub(super) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let setup = after.show_setup();
    let start = first_page(after);
    if setup == before.show_setup() && start == first_page(before) {
        return Ok(());
    }
    let count = u32::try_from(after.slides().len()).map_err(|_| Error::Limit)?;
    let window = match setup.kind {
        ShowKind::Presenter => false,
        ShowKind::Window { scrollbar: false } => true,
        _ => return Err(Error::Unrepresentable),
    };
    require(setup.animations && setup.narration)?;
    if let ShowPages::Range { last, .. } = setup.pages {
        require(last.is_none_or(|last| last == count))?;
    }
    let doc = parse(out.text(CONTENT)?)?;
    let root = doc.root_element();
    let presentation = body(root, DocumentApp::Show)?;
    let pages = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    require(pages.len() == after.slides().len())?;
    let mut edits = Edits::default();
    let mut values = BTreeMap::from([
        ("endless", setup.repeat.then(|| "true".to_owned())),
        (
            "pause",
            (setup.pause_ms > 0)
                .then(|| format!("PT{}.{:03}S", setup.pause_ms / 1000, setup.pause_ms % 1000)),
        ),
        ("force-manual", (!setup.timings).then(|| "true".to_owned())),
        ("full-screen", window.then(|| "false".to_owned())),
        ("start-page", None),
        ("show", None),
    ]);
    match &setup.pages {
        ShowPages::All => {}
        ShowPages::Custom(name) => {
            values.insert("show", Some(name.clone()));
        }
        ShowPages::Range { first, .. } => {
            let page = pages[*first as usize - 1];
            let current = page.attribute((DRAW, "name")).filter(|name| {
                !name.is_empty()
                    && pages
                        .iter()
                        .filter(|p| p.attribute((DRAW, "name")) == Some(name))
                        .count()
                        == 1
            });
            let name = match current {
                Some(name) => name.to_owned(),
                None => {
                    require(!page.has_attribute((DRAW, "name")))?;
                    let mut names = Names::default();
                    names.reserve(root);
                    let name = names.fresh("Slide ")?;
                    attribute(page, DRAW, "name", &name, &mut edits)?;
                    name
                }
            };
            values.insert("start-page", Some(name));
        }
    }
    if let Some(node) = unique(presentation, PRESENTATION, "settings")? {
        for (key, value) in values {
            if let Some(value) = value {
                attribute(node, PRESENTATION, key, &value, &mut edits)?;
            } else if let Some(old) = node.attribute_node((PRESENTATION, key)) {
                edits.replace(old.range(), String::new());
            }
        }
    } else {
        let mut attributes = String::new();
        for (key, value) in values {
            if let Some(value) = value {
                attributes.push_str(&format!(r#" p:{key}="{}""#, escape(&value)?));
            }
        }
        if !attributes.is_empty() {
            let at = pages.last().ok_or(Error::InvalidSlideIndex)?.range().end;
            edits.replace(
                at..at,
                format!(r#"<p:settings xmlns:p="{PRESENTATION}"{attributes}/>"#),
            );
        }
    }
    let edited = edits.apply(doc.input_text())?;
    let saved = parse(&edited)?;
    let presentation = body(saved.root_element(), DocumentApp::Show)?;
    let pages = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    let written = match unique(presentation, PRESENTATION, "settings")? {
        Some(node) => decode(node, &pages, after.custom_shows())?,
        None => (ShowSetup::default(), false),
    };
    require(!written.1 && written.0.equivalent(setup, count))?;
    out.set(CONTENT, edited)
}
