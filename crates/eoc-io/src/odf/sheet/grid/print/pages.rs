use super::*;
use crate::odf::slides::scaled_emu;
use eoc_model::{Orientation, PrintOrder, PrintPaper};

mod banner;
mod write;
pub(super) use write::Writer;

type Index<'a, 'i> = BTreeMap<&'a str, Option<Node<'a, 'i>>>;
const LAYOUT: &str = "page-layout";
const MASTER: &str = "master-page";
const PROPS: &str = "page-layout-properties";
const SCALE: [&str; 4] = ["scale-to", "scale-to-pages", "scale-to-X", "scale-to-Y"];
const MARGINS: [&str; 4] = ["margin-top", "margin-right", "margin-bottom", "margin-left"];

fn single<'a, 'i>(parent: Node<'a, 'i>, ns: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut children = parent.children().filter(|n| n.has_tag_name((ns, tag)));
    let first = children.next();
    if children.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

#[derive(Default)]
pub(in crate::odf::sheet::grid) struct Pages<'a, 'i> {
    layouts: Index<'a, 'i>,
    masters: Index<'a, 'i>,
    first: Option<&'a str>,
    default_properties: Option<Node<'a, 'i>>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Source<'a, 'i> {
    master: Option<Node<'a, 'i>>,
    layout: Option<Node<'a, 'i>>,
    properties: Option<Node<'a, 'i>>,
    defaults: Option<Node<'a, 'i>>,
}

impl<'a, 'i> Pages<'a, 'i> {
    pub(in crate::odf::sheet::grid) fn new(styles: Option<Node<'a, 'i>>) -> Result<Self> {
        let mut pages = Self::default();
        let Some(root) = styles else { return Ok(pages) };
        if let Some(common) = single(root, OFFICE, "styles")?
            && let Some(default) = single(common, STYLE, "default-page-layout")?
        {
            pages.default_properties = single(default, STYLE, PROPS)?;
        }
        for (group, kind, index) in [
            ("automatic-styles", LAYOUT, &mut pages.layouts),
            ("master-styles", MASTER, &mut pages.masters),
        ] {
            let Some(container) = single(root, OFFICE, group)? else {
                continue;
            };
            for entry in container
                .children()
                .filter(|n| n.has_tag_name((STYLE, kind)))
            {
                let name = entry
                    .attribute((STYLE, "name"))
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::InvalidPackage)?;
                if kind == MASTER {
                    pages.first.get_or_insert(name);
                }
                index
                    .entry(name)
                    .and_modify(|node| *node = None)
                    .or_insert(Some(entry));
            }
        }
        Ok(pages)
    }

    pub(super) fn resolve(
        &self,
        sheet: Node<'_, '_>,
        catalog: &styles::Catalog<'a, 'i>,
    ) -> Result<Source<'a, 'i>> {
        let binding = catalog.lookup(SHEET, sheet.attribute((TABLE, "style-name")), |style| {
            Ok(style.attribute((STYLE, "master-page-name")))
        })?;
        let master = binding
            .filter(|raw| !raw.is_empty())
            .or(self.first)
            .map(|name| {
                self.masters
                    .get(name)
                    .copied()
                    .flatten()
                    .ok_or(Error::InvalidPackage)
            })
            .transpose()?;
        let layout = master
            .map(|m| {
                if let Some(next) = m
                    .attribute((STYLE, "next-style-name"))
                    .filter(|s| !s.is_empty())
                {
                    self.masters
                        .get(next)
                        .copied()
                        .flatten()
                        .ok_or(Error::InvalidPackage)?;
                }
                let name = m
                    .attribute((STYLE, "page-layout-name"))
                    .ok_or(Error::InvalidPackage)?;
                self.layouts
                    .get(name)
                    .copied()
                    .flatten()
                    .ok_or(Error::InvalidPackage)
            })
            .transpose()?;
        Ok(Source {
            master,
            layout,
            properties: layout
                .map(|style| single(style, STYLE, PROPS))
                .transpose()?
                .flatten(),
            defaults: self.default_properties,
        })
    }
}

pub(super) fn same(a: &SheetPrintSettings, b: &SheetPrintSettings) -> bool {
    a.order == b.order
        && a.orientation == b.orientation
        && a.paper == b.paper
        && a.margins == b.margins
        && (a.banners == b.banners || a.banners.is_empty() && b.banners.is_empty())
        && a.first_page == b.first_page
        && a.gridlines == b.gridlines
        && a.headings == b.headings
        && a.centered == b.centered
        && scale(a.scale) == scale(b.scale)
}

fn length(raw: Option<&str>, default: u64) -> Result<u64> {
    let Some(value) = raw.map(str::trim) else {
        return Ok(default);
    };
    u64::try_from(scaled_emu(value, 1)?).map_err(|_| Error::InvalidXml)
}

// Validate the decimal grammar before distinguishing an exact integer from an unsupported scale.
fn percent(text: &str) -> Result<Option<u16>> {
    let raw = text.trim().strip_suffix('%').ok_or(Error::InvalidXml)?;
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(Error::InvalidXml);
    }
    if raw.starts_with('-') || fraction.bytes().any(|b| b != b'0') {
        return Ok(None);
    }
    Ok(whole.parse::<u16>().ok().filter(|v| (10..=400).contains(v)))
}

fn positive(raw: &str) -> Result<u32> {
    raw.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or(Error::InvalidXml)
}

fn scaling(source: Source<'_, '_>, root: Node<'_, '_>, unknown: &mut bool) -> Result<PrintScale> {
    let has_scale = |node: &Node<'_, '_>| SCALE.iter().any(|&key| node.has_attribute((STYLE, key)));
    let Some(node) = source.properties.filter(has_scale).or(source.defaults) else {
        return Ok(PrintScale::default());
    };
    let values = SCALE.map(|key| node.attribute((STYLE, key)));
    match values {
        [None, None, None, None] => Ok(PrintScale::default()),
        [Some(raw), None, None, None] => match percent(raw)? {
            Some(value) => Ok(PrintScale::Percent(value)),
            None => {
                *unknown = true;
                Ok(PrintScale::default())
            }
        },
        [None, Some(total), None, None] => Ok(scale(PrintScale::Pages(positive(total)?))),
        [None, None, width, height] => {
            if root.attribute((OFFICE, "version")) == Some("1.2") {
                return Err(Error::Unrepresentable);
            }
            Ok(PrintScale::Fit {
                width: width.map(positive).transpose()?.unwrap_or_default(),
                height: height.map(positive).transpose()?.unwrap_or_default(),
            })
        }
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn read(
    source: Source<'_, '_>,
    root: Node<'_, '_>,
    settings: &mut SheetPrintSettings,
) -> Result<bool> {
    let mut unknown = source.master.is_some_and(|m| {
        m.attribute((STYLE, "next-style-name"))
            .is_some_and(|name| !name.is_empty() && Some(name) != m.attribute((STYLE, "name")))
    });
    let property = |ns, key| {
        source
            .properties
            .and_then(|p| p.attribute((ns, key)))
            .or_else(|| source.defaults.and_then(|p| p.attribute((ns, key))))
    };
    settings.orientation = match property(STYLE, "print-orientation") {
        None | Some("portrait") => Orientation::Portrait,
        Some("landscape") => Orientation::Landscape,
        _ => return Err(Error::InvalidXml),
    };
    settings.order = match property(STYLE, "print-page-order") {
        None | Some("ttb") => PrintOrder::DownThenOver,
        Some("ltr") => PrintOrder::OverThenDown,
        _ => return Err(Error::InvalidXml),
    };
    settings.scale = scaling(source, root, &mut unknown)?;
    let (w, h) = settings.page_size();
    let width = length(property(FO, "page-width"), w)?;
    let height = length(property(FO, "page-height"), h)?;
    settings.paper = match settings.orientation {
        Orientation::Portrait => PrintPaper { width, height },
        Orientation::Landscape => PrintPaper {
            width: height,
            height: width,
        },
    };
    for (side, key) in settings.margins.iter_mut().zip(MARGINS) {
        let raw = [source.properties, source.defaults]
            .into_iter()
            .flatten()
            .find_map(|props| {
                props
                    .attribute((FO, key))
                    .or_else(|| props.attribute((FO, "margin")))
            });
        if let Some(relative) = raw.filter(|value| value.trim().ends_with('%')) {
            percent(relative)?;
            unknown = true;
            *side = 0;
        } else {
            *side = length(raw, *side)?;
        }
    }
    let printed = |item| {
        property(STYLE, "print")
            .is_some_and(|list| list.split_ascii_whitespace().any(|v| v == item))
    };
    settings.gridlines = printed("grid");
    settings.headings = printed("headers");
    settings.centered = match property(STYLE, "table-centering") {
        None | Some("none") => [false; 2],
        Some("horizontal") => [true, false],
        Some("vertical") => [false, true],
        Some("both") => [true; 2],
        _ => {
            unknown = true;
            [false; 2]
        }
    };
    settings.first_page = match property(STYLE, "first-page-number") {
        None | Some("continue") => None,
        Some(value) => {
            let number = value.trim().parse().ok();
            unknown |= number.is_none();
            number
        }
    };
    match banner::read(source, settings) {
        Ok(()) => {}
        Err(Error::Limit) => return Err(Error::Limit),
        Err(_) => unknown = true,
    }
    Ok(unknown)
}
