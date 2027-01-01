//! ODF 1.4 Part 3 §§16.10–16.12, 17.4–17.6 and 7.3–7.7.
use std::num::NonZeroU32;

use eoc_model::{
    Banner, BannerItem, BannerRun, BannerStyle, EMU_PER_PT, Format, PageBanners, Script,
    SheetBanners, Underline,
};

use super::*;
use crate::odf::slides::cm;
use crate::odf::{SVG, TEXT};
use crate::xml::escape;

const SIDES: [[&str; 2]; 3] = [
    ["header", "footer"],
    ["header-left", "footer-left"],
    ["header-first", "footer-first"],
];
const REGIONS: [&str; 3] = ["region-left", "region-center", "region-right"];

fn text_style<'a>(root: Node<'a, '_>, name: &str, key: (&str, &str)) -> Option<&'a str> {
    let mut next = Some(name);
    for _ in 0..64 {
        let wanted = next?;
        let style = root
            .children()
            .filter(|n| {
                n.has_tag_name((OFFICE, "automatic-styles")) || n.has_tag_name((OFFICE, "styles"))
            })
            .flat_map(|n| n.children())
            .find(|n| {
                n.has_tag_name((STYLE, "style"))
                    && n.attribute((STYLE, "name")) == Some(wanted)
                    && matches!(n.attribute((STYLE, "family")), Some("text" | "paragraph"))
            })?;
        let value = style
            .children()
            .find(|n| n.has_tag_name((STYLE, "text-properties")))
            .and_then(|n| n.attribute(key));
        if value.is_some() {
            return value;
        }
        next = style.attribute((STYLE, "parent-style-name"));
    }
    None
}

fn style(root: Node<'_, '_>, names: &[&str]) -> Result<BannerStyle> {
    let get = |ns, key| {
        names
            .iter()
            .rev()
            .find_map(|name| text_style(root, name, (ns, key)))
            .map(str::trim)
    };
    let color = get(FO, "color")
        .map(crate::odf::sheet::grid::look::color)
        .transpose()?;
    let size = match get(FO, "font-size") {
        Some(value) if !value.ends_with('%') => {
            let emu = scaled_emu(value, 100)?;
            u32::try_from((emu + i128::from(EMU_PER_PT) / 2) / i128::from(EMU_PER_PT))
                .ok()
                .and_then(NonZeroU32::new)
        }
        _ => None,
    };
    let shown = |key| get(STYLE, key).is_some_and(|value| value != "none");
    Ok(BannerStyle {
        format: Format {
            font_family: get(STYLE, "font-name")
                .or(get(FO, "font-family"))
                .map(|name| name.trim_matches(['\'', '"']).to_owned()),
            font_size_hundredths_pt: size,
            bold: matches!(
                get(FO, "font-weight"),
                Some("bold" | "600" | "700" | "800" | "900")
            )
            .then_some(true),
            italic: matches!(get(FO, "font-style"), Some("italic" | "oblique")).then_some(true),
            color_rgb: color,
            script: match get(STYLE, "text-position") {
                Some(value) if value.starts_with("super") => Some(Script::Superscript),
                Some(value) if value.starts_with("sub") => Some(Script::Subscript),
                _ => None,
            },
            ..Format::default()
        },
        underline: if !shown("text-underline-style") {
            Underline::None
        } else if get(STYLE, "text-underline-type") == Some("double") {
            Underline::Double
        } else {
            Underline::Single
        },
        strike: shown("text-line-through-style"),
    })
}

fn push(runs: &mut Vec<BannerRun>, style: &BannerStyle, item: BannerItem) {
    if let BannerItem::Text(text) = &item {
        if text.is_empty() {
            return;
        }
        if let Some(last) = runs.last_mut()
            && last.style == *style
            && let BannerItem::Text(previous) = &mut last.item
        {
            previous.push_str(text);
            return;
        }
    }
    runs.push(BannerRun {
        style: style.clone(),
        item,
    });
}

fn inline<'a>(
    root: Node<'a, '_>,
    node: Node<'a, '_>,
    names: &mut Vec<&'a str>,
    runs: &mut Vec<BannerRun>,
    last: &mut BannerStyle,
) -> Result<()> {
    let current = style(root, names)?;
    last.clone_from(&current);
    for child in node.children() {
        if child.is_text() {
            let mut text = String::new();
            for part in child.text().unwrap_or("").split_ascii_whitespace() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(part);
            }
            let raw = child.text().unwrap_or("");
            if raw.starts_with(|c: char| c.is_ascii_whitespace()) && !text.is_empty() {
                text.insert(0, ' ');
            }
            if raw.ends_with(|c: char| c.is_ascii_whitespace()) {
                text.push(' ');
            }
            push(runs, &current, BannerItem::Text(text));
            last.clone_from(&current);
            continue;
        }
        if child.tag_name().namespace() != Some(TEXT) {
            continue;
        }
        let cached = || child.text().unwrap_or("").to_owned();
        let item = match child.tag_name().name() {
            "span" => {
                let name = child.attribute((TEXT, "style-name"));
                names.extend(name);
                inline(root, child, names, runs, last)?;
                names.truncate(names.len() - usize::from(name.is_some()));
                continue;
            }
            "a" => {
                inline(root, child, names, runs, last)?;
                continue;
            }
            "s" => {
                let count = child.attribute((TEXT, "c")).map_or(Ok(1), positive)?;
                BannerItem::Text(" ".repeat(count.min(1024) as usize))
            }
            "tab" => BannerItem::Text("\t".into()),
            "line-break" => BannerItem::Text("\n".into()),
            "page-number" => {
                let offset = child
                    .attribute((TEXT, "page-adjust"))
                    .map(|v| v.trim().parse::<i32>().map_err(|_| Error::InvalidXml))
                    .transpose()?;
                BannerItem::Page(offset.unwrap_or(0))
            }
            "page-count" => BannerItem::Pages,
            // A fixed field keeps the value it was given.
            "date" if child.attribute((TEXT, "fixed")) != Some("true") => BannerItem::Date,
            "time" if child.attribute((TEXT, "fixed")) != Some("true") => BannerItem::Time,
            "sheet-name" => BannerItem::Sheet,
            "file-name" => match child.attribute((TEXT, "display")) {
                None | Some("full") => {
                    push(runs, &current, BannerItem::Folder);
                    BannerItem::File
                }
                Some("path") => BannerItem::Folder,
                Some("name-and-extension") => BannerItem::File,
                _ => BannerItem::Text(cached()),
            },
            _ => BannerItem::Text(cached()),
        };
        push(runs, &current, item);
        last.clone_from(&current);
    }
    Ok(())
}

fn section(root: Node<'_, '_>, node: Node<'_, '_>) -> Result<Vec<BannerRun>> {
    let mut runs = Vec::new();
    // A paragraph break continues the style of the text before it.
    let mut last = BannerStyle::default();
    for (index, line) in node
        .children()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .enumerate()
    {
        if index > 0 {
            push(&mut runs, &last, BannerItem::Text("\n".into()));
        }
        let mut names: Vec<_> = line.attribute((TEXT, "style-name")).into_iter().collect();
        inline(root, line, &mut names, &mut runs, &mut last)?;
    }
    Ok(runs)
}

fn banner(root: Node<'_, '_>, node: Node<'_, '_>) -> Result<Banner> {
    let mut banner = Banner::default();
    let mut regions = false;
    for (runs, name) in banner.sections.iter_mut().zip(REGIONS) {
        if let Some(region) = single(node, STYLE, name)? {
            regions = true;
            *runs = section(root, region)?;
        }
    }
    if !regions {
        // Spreadsheet text outside the regions belongs to the center one.
        banner.sections[1] = section(root, node)?;
    }
    Ok(banner)
}

/// The layout element of a header or footer, and its spacing towards the page body.
fn area(footer: bool) -> (&'static str, &'static str) {
    if footer {
        ("footer-style", "margin-top")
    } else {
        ("header-style", "margin-bottom")
    }
}

/// Height that the header or footer takes from the page body, with its spacing.
fn extent(layout: Option<Node<'_, '_>>, footer: bool) -> Result<u64> {
    let (name, gap) = area(footer);
    let props = layout
        .map(|n| single(n, STYLE, name))
        .transpose()?
        .flatten()
        .map(|n| single(n, STYLE, "header-footer-properties"))
        .transpose()?
        .flatten();
    let Some(props) = props else { return Ok(0) };
    let size = props
        .attribute((SVG, "height"))
        .or_else(|| props.attribute((FO, "min-height")));
    let gap = props
        .attribute((FO, gap))
        .filter(|value| !value.trim().ends_with('%'));
    length(size, 0)?
        .checked_add(length(gap, 0)?)
        .ok_or(Error::InvalidXml)
}

fn shown<'a, 'i>(master: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    Ok(single(master, STYLE, name)?
        .filter(|n| !matches!(n.attribute((STYLE, "display")), Some("false" | "0"))))
}

/// The margins become those of the cells. The page margins stay the distance of the banners.
pub(super) fn read(source: Source<'_, '_>, settings: &mut SheetPrintSettings) -> Result<()> {
    let Some(master) = source.master else {
        return Ok(());
    };
    let root = master.document().root_element();
    let side = |name| -> Result<Option<Banner>> {
        shown(master, name)?.map(|n| banner(root, n)).transpose()
    };
    let [odd, even, first] = SIDES.map(|names| names.map(side));
    let odd = {
        let [header, footer] = odd;
        [header?, footer?]
    };
    let present = [odd[0].is_some(), odd[1].is_some()];
    let [header, footer] = odd.map(Option::unwrap_or_default);
    let odd = PageBanners { header, footer };
    let other = |sides: [Result<Option<Banner>>; 2]| -> Result<Option<PageBanners>> {
        let [header, footer] = sides;
        Ok(match (header?, footer?) {
            (None, None) => None,
            (header, footer) => Some(PageBanners {
                header: header.unwrap_or_else(|| odd.header.clone()),
                footer: footer.unwrap_or_else(|| odd.footer.clone()),
            }),
        })
    };
    let banners = SheetBanners {
        even: other(even)?,
        first: other(first)?,
        odd: odd.clone(),
        // Banners keep their own size when the cells are scaled.
        scaled: false,
        ..SheetBanners::default()
    };
    if banners.is_empty() {
        return Ok(());
    }
    let mut margins = settings.margins;
    for (index, edge) in [(0, 0), (1, 2)] {
        if present[index] {
            margins[edge] = margins[edge]
                .checked_add(extent(source.layout, index == 1)?)
                .ok_or(Error::InvalidXml)?;
        }
    }
    settings.banners = banners;
    settings.banners.margins = [settings.margins[0], settings.margins[2]];
    settings.margins = margins;
    Ok(())
}

/// The page margins, and the heights of the header and footer between them and the cells.
pub(super) fn split(
    master: Option<Node<'_, '_>>,
    changed: bool,
    target: &SheetPrintSettings,
) -> Result<([u64; 4], [Option<u64>; 2])> {
    let mut margins = target.margins;
    let mut heights = [None; 2];
    if target.banners.is_empty() {
        return Ok((margins, heights));
    }
    for (footer, edge) in [(false, 0), (true, 2)] {
        let present = match master {
            Some(master) if !changed => shown(master, SIDES[0][usize::from(footer)])?.is_some(),
            _ => changed,
        };
        if present {
            margins[edge] = target.banner_distance(footer);
            heights[usize::from(footer)] = Some(target.margins[edge] - margins[edge]);
        }
    }
    Ok((margins, heights))
}

/// Changes only the height in a stored layout. Returns the element that the layout lacks.
pub(super) fn resize(
    layout: Option<Node<'_, '_>>,
    footer: bool,
    height: u64,
    edits: &mut Edits,
) -> Result<String> {
    if extent(layout, footer)? == height {
        return Ok(String::new());
    }
    let (name, gap) = area(footer);
    let properties = format!(
        r#"<style:header-footer-properties xmlns:style="{STYLE}" xmlns:svg="{SVG}" svg:height="{}"/>"#,
        cm(height.into())
    );
    let style = layout
        .map(|n| single(n, STYLE, name))
        .transpose()?
        .flatten();
    let Some(style) = style else {
        return Ok(format!(
            r#"<style:{name} xmlns:style="{STYLE}">{properties}</style:{name}>"#
        ));
    };
    let Some(props) = single(style, STYLE, "header-footer-properties")? else {
        edits.append(style, properties)?;
        return Ok(String::new());
    };
    let space = props
        .attribute((FO, gap))
        .filter(|value| !value.trim().ends_with('%'));
    let own = match height.checked_sub(length(space, 0)?) {
        Some(own) => own,
        None => {
            styles::attr(props, FO, gap, Some("0cm"), edits)?;
            height
        }
    };
    let (ns, key) = if props.has_attribute((SVG, "height")) {
        (SVG, "height")
    } else {
        (FO, "min-height")
    };
    styles::attr(props, ns, key, Some(&cm(own.into())), edits)?;
    Ok(String::new())
}

/// Text styles and master content for changed banners.
pub(super) struct Encoded {
    pub styles: String,
    pub content: String,
}

fn encode_style(style: &BannerStyle, name: &str) -> Result<String> {
    let mut attrs = String::new();
    let format = &style.format;
    let mut add = |key: &str, value: &str| -> Result<()> {
        append(&mut attrs, &format!(r#" {key}="{}""#, escape(value)?))
    };
    if let Some(family) = &format.font_family {
        add("fo:font-family", &format!("'{family}'"))?;
    }
    if let Some(size) = format.font_size_hundredths_pt {
        add(
            "fo:font-size",
            &format!("{}pt", f64::from(size.get()) / 100.),
        )?;
    }
    if format.bold == Some(true) {
        add("fo:font-weight", "bold")?;
    }
    if format.italic == Some(true) {
        add("fo:font-style", "italic")?;
    }
    if let Some([r, g, b]) = format.color_rgb {
        add("fo:color", &format!("#{r:02x}{g:02x}{b:02x}"))?;
    }
    match format.script {
        Some(Script::Superscript) => add("style:text-position", "super 58%")?,
        Some(Script::Subscript) => add("style:text-position", "sub 58%")?,
        _ => {}
    }
    if style.underline != Underline::None {
        add("style:text-underline-style", "solid")?;
        if style.underline == Underline::Double {
            add("style:text-underline-type", "double")?;
        }
    }
    if style.strike {
        add("style:text-line-through-style", "solid")?;
    }
    Ok(format!(
        r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}" style:family="text"><style:text-properties{attrs}/></style:style>"#
    ))
}

fn encode_section(
    runs: &[BannerRun],
    names: &mut BTreeMap<BannerStyle, String>,
    prefix: &str,
    styles: &mut String,
) -> Result<String> {
    let mut out = String::from("<text:p>");
    for run in runs {
        let mut body = String::new();
        match &run.item {
            BannerItem::Text(text) => {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        body.push_str("</text:p><text:p>");
                    }
                    body.push_str(&crate::odf::text::content(line, false)?);
                }
            }
            BannerItem::Page(0) => body.push_str("<text:page-number>1</text:page-number>"),
            BannerItem::Page(offset) => body.push_str(&format!(
                r#"<text:page-number text:page-adjust="{offset}">1</text:page-number>"#
            )),
            BannerItem::Pages => body.push_str("<text:page-count>1</text:page-count>"),
            BannerItem::Date => body.push_str("<text:date/>"),
            BannerItem::Time => body.push_str("<text:time/>"),
            BannerItem::File => {
                body.push_str(r#"<text:file-name text:display="name-and-extension"/>"#);
            }
            BannerItem::Folder => body.push_str(r#"<text:file-name text:display="path"/>"#),
            BannerItem::Sheet => body.push_str("<text:sheet-name/>"),
            BannerItem::Picture => return Err(Error::Unrepresentable),
        }
        if run.style == BannerStyle::default() {
            append(&mut out, &body)?;
            continue;
        }
        let name = match names.get(&run.style) {
            Some(name) => name.clone(),
            None => {
                let name = format!("{prefix}t{}", names.len() + 1);
                append(styles, &encode_style(&run.style, &name)?)?;
                names.insert(run.style.clone(), name.clone());
                name
            }
        };
        let open = format!(r#"<text:span text:style-name="{name}">"#);
        let body = body.replace(
            "</text:p><text:p>",
            &format!("</text:span></text:p><text:p>{open}"),
        );
        append(&mut out, &format!("{open}{body}</text:span>"))?;
    }
    append(&mut out, "</text:p>")?;
    Ok(out)
}

/// `prefix` names a new master page, so its text styles cannot meet a present name.
pub(super) fn encode(target: &SheetPrintSettings, prefix: &str, version: &str) -> Result<Encoded> {
    let banners = &target.banners;
    let mut out = Encoded {
        styles: String::new(),
        content: String::new(),
    };
    if banners.is_empty() {
        return Ok(out);
    }
    if banners.scaled || !banners.aligned || banners.first.is_some() && version == "1.2" {
        return Err(Error::Unrepresentable);
    }
    let mut names = BTreeMap::new();
    let pages = [
        Some(&banners.odd),
        banners.even.as_ref(),
        banners.first.as_ref(),
    ];
    for side in 0..2 {
        for (page, sides) in pages.iter().zip(SIDES) {
            let Some(page) = page else { continue };
            let banner = if side == 0 {
                &page.header
            } else {
                &page.footer
            };
            let name = sides[side];
            append(
                &mut out.content,
                &format!(r#"<style:{name} xmlns:style="{STYLE}" xmlns:text="{TEXT}">"#),
            )?;
            for (runs, region) in banner.sections.iter().zip(REGIONS) {
                let text = encode_section(runs, &mut names, prefix, &mut out.styles)?;
                append(
                    &mut out.content,
                    &format!("<style:{region}>{text}</style:{region}>"),
                )?;
            }
            append(&mut out.content, &format!("</style:{name}>"))?;
        }
    }
    Ok(out)
}
