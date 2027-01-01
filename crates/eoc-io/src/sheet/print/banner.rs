//! ISO/IEC 29500-1 §18.3.1.39 and §18.3.1.46.
use std::num::NonZeroU32;

use eoc_model::{
    Banner, BannerItem, BannerRun, BannerStyle, Format, PageBanners, Script, SheetBanners,
    Underline,
};

use super::*;
use crate::sheet::strings;
use crate::sheet::styles::Colors;

const TAG: &str = "headerFooter";

struct Parser<'a> {
    rest: &'a str,
    colors: &'a Colors,
    style: BannerStyle,
    text: String,
    section: usize,
    banner: Banner,
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

impl Parser<'_> {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.item(BannerItem::Text(text));
        }
    }

    fn item(&mut self, item: BannerItem) {
        let style = self.style.clone();
        self.banner.sections[self.section].push(BannerRun { style, item });
    }

    fn take(&mut self, bytes: usize) -> &str {
        let (head, rest) = self.rest.split_at(bytes);
        self.rest = rest;
        head
    }

    fn font(&mut self) {
        let Some((name, rest)) = self.rest.split_once('"') else {
            return;
        };
        self.rest = rest;
        let (family, face) = name.split_once(',').unwrap_or((name, ""));
        let format = &mut self.style.format;
        // A hyphen keeps the current font.
        if family != "-" && !family.is_empty() {
            format.font_family = Some(family.to_owned());
        }
        let face = face.to_ascii_lowercase();
        format.bold = face.contains("bold").then_some(true);
        format.italic = (face.contains("italic") || face.contains("oblique")).then_some(true);
    }

    // Six hexadecimal digits, or a theme slot with a signed tint in hundredths.
    fn color(&mut self) -> Result<()> {
        let theme = self.rest.as_bytes().get(2).copied();
        if let (Some(sign @ (b'+' | b'-')), Some(value)) = (theme, self.rest.get(..6)) {
            let slot = number(&value[..2])?;
            let tint = f64::from(number(&value[3..])?) / 100.;
            let tint = if sign == b'-' { -tint } else { tint };
            self.style.format.color_rgb = Some(self.colors.theme(slot, tint)?);
        } else {
            let value = self
                .rest
                .get(..6)
                .filter(|v| v.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or(Error::InvalidXml)?;
            let [_, r, g, b] = u32::from_str_radix(value, 16)
                .map_err(|_| Error::InvalidXml)?
                .to_be_bytes();
            self.style.format.color_rgb = Some([r, g, b]);
        }
        self.take(6);
        Ok(())
    }

    fn page(&mut self) -> Result<()> {
        let mut offset = 0;
        if let Some(sign @ (b'+' | b'-')) = self.rest.as_bytes().first().copied() {
            let count = digits(&self.rest[1..]);
            if count != 0 {
                let value = self.take(count + 1)[1..]
                    .parse::<i32>()
                    .map_err(|_| Error::InvalidXml)?;
                offset = if sign == b'-' { -value } else { value };
            }
        }
        self.item(BannerItem::Page(offset));
        Ok(())
    }

    fn script(&mut self, script: Script) {
        let current = &mut self.style.format.script;
        *current = (*current != Some(script)).then_some(script);
    }

    fn run(mut self) -> Result<Banner> {
        while let Some(at) = self.rest.find('&') {
            self.text.push_str(&self.rest[..at]);
            self.rest = &self.rest[at + 1..];
            let Some(code) = self.rest.chars().next() else {
                break;
            };
            if code == '&' {
                self.text.push('&');
                self.rest = &self.rest[1..];
                continue;
            }
            self.flush();
            if code.is_ascii_digit() {
                let count = digits(self.rest);
                let size = self.take(count).parse::<u32>().ok();
                let size = size
                    .and_then(|v| v.checked_mul(100))
                    .ok_or(Error::InvalidXml)?;
                self.style.format.font_size_hundredths_pt = NonZeroU32::new(size.min(40_900));
                continue;
            }
            self.rest = &self.rest[code.len_utf8()..];
            let format = &mut self.style.format;
            let toggle = |value: &mut Option<bool>| *value = value.is_none().then_some(true);
            match code.to_ascii_uppercase() {
                'L' | 'C' | 'R' => {
                    self.section = match code.to_ascii_uppercase() {
                        'L' => 0,
                        'C' => 1,
                        _ => 2,
                    };
                    self.style = BannerStyle::default();
                }
                '"' => self.font(),
                'B' => toggle(&mut format.bold),
                'I' => toggle(&mut format.italic),
                'U' | 'E' => {
                    let kind = if code.eq_ignore_ascii_case(&'U') {
                        Underline::Single
                    } else {
                        Underline::Double
                    };
                    self.style.underline = if self.style.underline == kind {
                        Underline::None
                    } else {
                        kind
                    };
                }
                'S' => self.style.strike = !self.style.strike,
                'X' => self.script(Script::Superscript),
                'Y' => self.script(Script::Subscript),
                'K' => self.color()?,
                'P' => self.page()?,
                'N' => self.item(BannerItem::Pages),
                'D' => self.item(BannerItem::Date),
                'T' => self.item(BannerItem::Time),
                'F' => self.item(BannerItem::File),
                'Z' => self.item(BannerItem::Folder),
                'A' => self.item(BannerItem::Sheet),
                'G' => self.item(BannerItem::Picture),
                // Outline and shadow change nothing on paper. Other codes print nothing.
                _ => {}
            }
        }
        self.text.push_str(self.rest);
        self.flush();
        Ok(self.banner)
    }
}

fn parse_codes(text: &str, colors: &Colors) -> Result<Banner> {
    let parser = Parser {
        rest: text,
        colors,
        style: BannerStyle::default(),
        text: String::new(),
        // Text before the first section code belongs to the center.
        section: 1,
        banner: Banner::default(),
    };
    parser.run()
}

fn face(format: &Format) -> &'static str {
    match (format.bold, format.italic) {
        (None, None) => "Regular",
        (Some(_), None) => "Bold",
        (None, Some(_)) => "Italic",
        _ => "Bold Italic",
    }
}

fn encode(banner: &Banner) -> Result<String> {
    let mut out = String::new();
    for (code, runs) in ["&L", "&C", "&R"].into_iter().zip(&banner.sections) {
        if runs.is_empty() {
            continue;
        }
        out.push_str(code);
        let mut style = BannerStyle::default();
        for run in runs {
            let (old, new) = (&style.format, &run.style.format);
            if old.font_family != new.font_family
                || old.bold != new.bold
                || old.italic != new.italic
            {
                let family = new.font_family.as_deref().unwrap_or("-");
                if family.contains(['"', ',']) {
                    return Err(Error::Unrepresentable);
                }
                if new.font_family.is_none() && old.font_family.is_some() {
                    return Err(Error::Unrepresentable);
                }
                out.push_str(&format!("&\"{family},{}\"", face(new)));
            }
            if let Some(size) = new.font_size_hundredths_pt
                && old.font_size_hundredths_pt != new.font_size_hundredths_pt
            {
                if !size.get().is_multiple_of(100) {
                    return Err(Error::Unrepresentable);
                }
                out.push_str(&format!("&{}", size.get() / 100));
            } else if old.font_size_hundredths_pt != new.font_size_hundredths_pt {
                return Err(Error::Unrepresentable);
            }
            if old.color_rgb != new.color_rgb {
                let [r, g, b] = new.color_rgb.unwrap_or_default();
                out.push_str(&format!("&K{r:02X}{g:02X}{b:02X}"));
            }
            if old.script != new.script {
                out.push_str(match new.script.or(old.script) {
                    Some(Script::Superscript) => "&X",
                    _ => "&Y",
                });
            }
            if style.underline != run.style.underline {
                out.push_str(match (style.underline, run.style.underline) {
                    (_, Underline::Double) | (Underline::Double, Underline::None) => "&E",
                    _ => "&U",
                });
            }
            if style.strike != run.style.strike {
                out.push_str("&S");
            }
            match &run.item {
                BannerItem::Text(text) => {
                    // Naming the current font again ends a number that the text would extend.
                    if text.starts_with(|c: char| c.is_ascii_digit())
                        && out.ends_with(|c: char| c.is_ascii_digit())
                    {
                        out.push_str(&format!("&\"-,{}\"", face(new)));
                    }
                    out.push_str(&text.replace('&', "&&"));
                }
                BannerItem::Page(0) => out.push_str("&P"),
                BannerItem::Page(offset) => out.push_str(&format!("&P{offset:+}")),
                BannerItem::Pages => out.push_str("&N"),
                BannerItem::Date => out.push_str("&D"),
                BannerItem::Time => out.push_str("&T"),
                BannerItem::File => out.push_str("&F"),
                BannerItem::Folder => out.push_str("&Z"),
                BannerItem::Sheet => out.push_str("&A"),
                BannerItem::Picture => out.push_str("&G"),
            }
            style = run.style.clone();
        }
    }
    // §18.3.1.39 limits each string to 255 characters.
    if out.encode_utf16().count() > 255 {
        return Err(Error::Unrepresentable);
    }
    Ok(out)
}

const PARTS: [[&str; 2]; 3] = [
    ["oddHeader", "oddFooter"],
    ["evenHeader", "evenFooter"],
    ["firstHeader", "firstFooter"],
];

pub(super) fn read(sheet: Node<'_, '_>, colors: &Colors, out: &mut SheetBanners) -> Result<()> {
    let Some(node) = child(sheet, TAG)? else {
        return Ok(());
    };
    out.scaled = flag(node, "scaleWithDoc")?.unwrap_or(true);
    out.aligned = flag(node, "alignWithMargins")?.unwrap_or(true);
    let page = |names: [&'static str; 2]| -> Result<PageBanners> {
        let banner = |name| -> Result<Banner> {
            let text = child(node, name)?.and_then(|n| n.text()).unwrap_or("");
            parse_codes(&strings::decode(text)?, colors)
        };
        Ok(PageBanners {
            header: banner(names[0])?,
            footer: banner(names[1])?,
        })
    };
    out.odd = page(PARTS[0])?;
    if flag(node, "differentOddEven")? == Some(true) {
        out.even = Some(page(PARTS[1])?);
    }
    if flag(node, "differentFirst")? == Some(true) {
        out.first = Some(page(PARTS[2])?);
    }
    Ok(())
}

pub(super) fn write(
    sheet: Node<'_, '_>,
    ns: &str,
    old: &SheetBanners,
    new: &SheetBanners,
    edits: &mut Edits,
) -> Result<()> {
    let same = SheetBanners {
        margins: new.margins,
        ..old.clone()
    };
    if same == *new {
        return Ok(());
    }
    let node = child(sheet, TAG)?;
    let mut attrs = Vec::new();
    for (key, before, after) in [
        ("differentOddEven", old.even.is_some(), new.even.is_some()),
        ("differentFirst", old.first.is_some(), new.first.is_some()),
        ("scaleWithDoc", old.scaled, new.scaled),
        ("alignWithMargins", old.aligned, new.aligned),
    ] {
        if before != after {
            attrs.push((key, u8::from(after).to_string()));
        }
    }
    let empty = PageBanners::default();
    let pages = |value: &SheetBanners| {
        [Some(&value.odd), value.even.as_ref(), value.first.as_ref()]
            .map(|page| page.unwrap_or(&empty).clone())
    };
    let mut tail = String::new();
    let order: Vec<_> = PARTS.into_iter().flatten().collect();
    for (index, (before, after)) in pages(old).iter().zip(&pages(new)).enumerate() {
        for (side, (a, b)) in [
            (&before.header, &after.header),
            (&before.footer, &after.footer),
        ]
        .into_iter()
        .enumerate()
        {
            if a == b {
                continue;
            }
            let name = PARTS[index][side];
            let text = strings::encode(&encode(b)?)?;
            let xml = format!(r#"<{name} xmlns="{ns}" xml:space="preserve">{text}</{name}>"#);
            let Some(node) = node else {
                tail.push_str(&xml);
                continue;
            };
            if let Some(present) = child(node, name)? {
                direct(node, present)?;
                edits.replace(
                    present.range(),
                    if b.is_empty() { String::new() } else { xml },
                );
                continue;
            }
            let position = order.iter().position(|v| *v == name).unwrap_or(0);
            let next = xml::children(node).find(|n| {
                n.tag_name().namespace() == Some(ns)
                    && order[position + 1..].contains(&n.tag_name().name())
            });
            if let Some(next) = next {
                direct(node, next)?;
                let at = next.range().start;
                edits.replace(at..at, xml);
            } else {
                tail.push_str(&xml);
            }
        }
    }
    if let Some(node) = node {
        direct(sheet, node)?;
        for (key, value) in attrs {
            set_attribute(node, key, &value, edits)?;
        }
        if !tail.is_empty() {
            edits.append(node, tail)?;
        }
        return Ok(());
    }
    let attrs: String = attrs
        .iter()
        .map(|(key, value)| format!(r#" {key}="{value}""#))
        .collect();
    insert(
        sheet,
        TAG,
        format!(r#"<{TAG} xmlns="{ns}"{attrs}>{tail}</{TAG}>"#),
        edits,
    )
}
