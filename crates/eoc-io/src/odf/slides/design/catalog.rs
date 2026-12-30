use super::styles::{Scope, Styles};
use super::*;

pub(in crate::odf::slides) struct Catalog<'a, 'i> {
    pub(in crate::odf::slides) design: SlideDesign,
    pub(super) masters: BTreeMap<&'a str, Node<'a, 'i>>,
    pub(super) frames: BTreeMap<(&'a str, Placeholder), Node<'a, 'i>>,
    pub(super) layouts: BTreeMap<String, &'a str>,
}

fn key(master: &str, layout: &str) -> String {
    if layout.is_empty() {
        master.to_owned()
    } else {
        format!("{}:{master}{layout}", master.len())
    }
}

fn template<'a>(page: Node<'a, '_>) -> &'a str {
    page.attribute((PRESENTATION, "presentation-page-layout-name"))
        .unwrap_or("")
}

pub(super) fn fallback<T: Default>(result: Result<T>) -> Result<T> {
    match result {
        Err(Error::Unsupported) => Ok(T::default()),
        other => other,
    }
}

impl<'a, 'i> Catalog<'a, 'i> {
    pub(in crate::odf::slides) fn read(
        body: Node<'a, 'i>,
        sheet: Option<Node<'a, 'i>>,
        styles: &Styles<'a, 'i>,
    ) -> Result<Self> {
        let mut design = SlideDesign::default();
        design.defaults.text = fallback(styles.defaults())?;
        let mut masters = BTreeMap::new();
        let mut frames = BTreeMap::new();
        let mut ambiguous = BTreeSet::new();
        let mut layouts = BTreeMap::new();
        let mut templates = BTreeMap::new();
        for root in sheet.into_iter().chain([body.document().root_element()]) {
            for section in root.children().filter(Node::is_element) {
                if section.has_tag_name((OFFICE, "styles")) {
                    for item in section
                        .children()
                        .filter(|n| n.has_tag_name((STYLE, "presentation-page-layout")))
                    {
                        let Some(name) = item.attribute((STYLE, "name")) else {
                            continue;
                        };
                        let mut layer = SlideLayer::default();
                        for slot in item
                            .children()
                            .filter(|n| n.has_tag_name((PRESENTATION, "placeholder")))
                        {
                            if let Some(key) =
                                slot.attribute((PRESENTATION, "object")).and_then(role)
                            {
                                layer.placeholders.entry(key).or_default();
                                if let Some(bounds) = paper::frame(slot)? {
                                    layer.placeholder_frames.insert(key, bounds);
                                }
                            }
                        }
                        if templates.insert(name, layer).is_some() {
                            return Err(Error::InvalidPackage);
                        }
                    }
                }
                if !section.has_tag_name((OFFICE, "master-styles")) {
                    continue;
                }
                for item in section
                    .children()
                    .filter(|n| n.has_tag_name((STYLE, "master-page")))
                {
                    let name = item
                        .attribute((STYLE, "name"))
                        .filter(|n| !n.trim().is_empty())
                        .ok_or(Error::InvalidPackage)?;
                    if masters.insert(name, item).is_some() {
                        return Err(Error::InvalidPackage);
                    }
                    let mut master = SlideMaster::default();
                    master.layer.background = fallback(styles.background(item, Scope::Sheet))?;
                    styles.display(item, Scope::Sheet, &mut master.layer)?;
                    for frame in item.children().filter(|n| n.has_tag_name((DRAW, "frame"))) {
                        let Some(role) = placeholder(frame) else {
                            continue;
                        };
                        if ambiguous.contains(&(name, role)) {
                            continue;
                        }
                        if frames.insert((name, role), frame).is_some() {
                            ambiguous.insert((name, role));
                            frames.remove(&(name, role));
                            master.layer.placeholders.remove(&role);
                            master.layer.placeholder_frames.remove(&role);
                            continue;
                        }
                        let props = fallback(styles.frame(frame, Scope::Sheet, None))?;
                        master.layer.placeholders.insert(role, props);
                        if let Some(bounds) = paper::frame(frame)? {
                            master.layer.placeholder_frames.insert(role, bounds);
                        }
                    }
                    design.masters.insert(name.to_owned(), master);
                    layouts.insert(name.to_owned(), "");
                    design.layouts.insert(
                        name.to_owned(),
                        SlideLayout {
                            master: name.to_owned(),
                            layer: SlideLayer::default(),
                        },
                    );
                }
            }
        }
        for page in units(body, DocumentApp::Show) {
            let Some(master) = page.attribute((DRAW, "master-page-name")) else {
                continue;
            };
            let layout = template(page);
            if layout.is_empty() || !masters.contains_key(master) {
                continue;
            }
            let id = key(master, layout);
            if let Some(existing) = layouts.get(&id) {
                if *existing != layout {
                    return Err(Error::InvalidPackage);
                }
                continue;
            }
            layouts.insert(id.clone(), layout);
            design.layouts.insert(
                id,
                SlideLayout {
                    master: master.to_owned(),
                    layer: templates.get(layout).cloned().unwrap_or_default(),
                },
            );
        }
        Ok(Self {
            design,
            masters,
            frames,
            layouts,
        })
    }

    pub(in crate::odf::slides) fn page(
        &self,
        page: Node<'_, '_>,
        styles: &Styles<'_, '_>,
    ) -> Result<PageDesign> {
        let layout = page
            .attribute((DRAW, "master-page-name"))
            .filter(|name| self.masters.contains_key(name))
            .map(|master| key(master, template(page)));
        let background = fallback(styles.background(page, Scope::Content))?;
        let mut layer = SlideLayer {
            background,
            ..Default::default()
        };
        styles.display(page, Scope::Content, &mut layer)?;
        Ok(PageDesign {
            layout,
            layer,
            ..Default::default()
        })
    }

    pub(super) fn inherited(
        &self,
        page: &PageDesign,
        role: Option<Placeholder>,
    ) -> Option<&'a str> {
        let layout = self.design.layouts.get(page.layout.as_ref()?)?;
        let frame = self.frames.get(&(layout.master.as_str(), role?))?;
        frame.attribute((PRESENTATION, "style-name"))
    }
}
