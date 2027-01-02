//! ODF 1.4 Part 3 §§16.32–16.34, 17.19–17.20.
use std::sync::Arc;

use eoc_model::{Alignment, ListLevel, ListSuffix, Marker, NumberFormat};
use roxmltree::Node;

use super::super::references::field::synchronized;
use super::{points, signed};
use crate::odf::{OFFICE, STYLE, TEXT, text::FO};
use crate::xml::escape;
use crate::{Error, Result};

/// A level that shows its text and no number.
fn literal(level: &ListLevel) -> bool {
    level.marker != Marker::Bullet && !level.pattern.contains('%')
}

/// The levels as ODT holds them, and for each level the names of what it lost.
pub(crate) fn hold(levels: &[ListLevel]) -> (Vec<ListLevel>, Vec<Vec<&'static str>>) {
    let held = levels.iter().enumerate().map(|(index, level)| {
        let depth = index + 1;
        let mut level = level.clone();
        let mut lost = Vec::new();
        if level.restart_after.take().is_some() {
            lost.push("list-restart");
        }
        if level.tab == level.indent || level.suffix != ListSuffix::Tab {
            level.tab = None;
        }
        match level.alignment {
            Some(Alignment::Start) => level.alignment = None,
            Some(Alignment::Justify | Alignment::Distribute) => {
                level.alignment = None;
                lost.push("list-alignment");
            }
            _ => {}
        }
        let known = |format| NUMBERS.iter().any(|(number, _)| *number == format);
        match level.marker {
            Marker::Bullet => {
                level.start = 1;
                if level.pattern.chars().count() != 1 {
                    level.marker = Marker::Number(NumberFormat::Decimal);
                }
            }
            Marker::Number(format) if !known(format) => {
                level.marker = Marker::Number(NumberFormat::Decimal);
                if level.pattern.contains('%') {
                    lost.push("number-format");
                }
            }
            Marker::Number(_) => {}
        }
        if literal(&level) {
            level.marker = Marker::Number(NumberFormat::Decimal);
        } else if level.marker != Marker::Bullet && marker(&level, depth).is_err() {
            // The text before the first and after the last number stays.
            let digit = |c: char| c == '%' || c.is_ascii_digit();
            let first = level.pattern.find('%').unwrap_or_default();
            let last = level.pattern.rfind('%').unwrap_or_default();
            let prefix = &level.pattern[..first];
            let suffix = level.pattern[last..].trim_start_matches(digit);
            level.pattern = format!("{prefix}%{depth}{suffix}");
            lost.push("list-pattern");
        }
        (level, lost)
    });
    held.unzip()
}

const NUMBERS: [(NumberFormat, &str); 5] = [
    (NumberFormat::Decimal, "1"),
    (NumberFormat::UpperRoman, "I"),
    (NumberFormat::LowerRoman, "i"),
    (NumberFormat::UpperLetter, "A"),
    (NumberFormat::LowerLetter, "a"),
];

/// How Word names these numbers in ODT.
const WORD_CHINESE: &str = "一, 十, 一○○(简), ...";

fn placeholders(depth: usize, count: usize) -> String {
    (depth + 1 - count..=depth)
        .map(|n| format!("%{n}"))
        .collect::<Vec<_>>()
        .join(".")
}

fn properties(style: Node<'_, '_>) -> Result<(ListSuffix, i32, i32)> {
    let Some(props) = style
        .children()
        .find(|n| n.has_tag_name((STYLE, "list-level-properties")))
    else {
        return Ok((ListSuffix::Space, 0, 0));
    };
    let distance = |key| {
        props
            .attribute((TEXT, key))
            .map(signed)
            .transpose()
            .map(Option::unwrap_or_default)
    };
    match props.attribute((TEXT, "list-level-position-and-space-mode")) {
        None | Some("label-width-and-position") => {
            let width = distance("min-label-width")?;
            let indent = distance("space-before")?
                .checked_add(width)
                .ok_or(Error::Limit)?;
            Ok((
                ListSuffix::Space,
                indent,
                width.checked_neg().ok_or(Error::Limit)?,
            ))
        }
        Some("label-alignment") => {
            let align = props
                .children()
                .find(|n| n.has_tag_name((STYLE, "list-level-label-alignment")))
                .ok_or(Error::Unsupported)?;
            let indent = align
                .attribute((FO, "margin-left"))
                .map(signed)
                .transpose()?
                .unwrap_or_default();
            let first = align
                .attribute((FO, "text-indent"))
                .map(signed)
                .transpose()?
                .unwrap_or_default();
            let suffix = match align
                .attribute((TEXT, "label-followed-by"))
                .unwrap_or("listtab")
            {
                "listtab" => ListSuffix::Tab,
                "space" => ListSuffix::Space,
                "nothing" => ListSuffix::Nothing,
                _ => return Err(Error::Unsupported),
            };
            Ok((suffix, indent, first))
        }
        _ => Err(Error::Unsupported),
    }
}

fn level(style: Node<'_, '_>, depth: usize) -> Result<ListLevel> {
    let prefix = style.attribute((STYLE, "num-prefix")).unwrap_or("");
    let suffix = style.attribute((STYLE, "num-suffix")).unwrap_or("");
    let (marker, pattern, start) = if style.has_tag_name((TEXT, "list-level-style-bullet")) {
        let bullet = style
            .attribute((TEXT, "bullet-char"))
            .ok_or(Error::Unsupported)?;
        if bullet.chars().count() != 1 {
            return Err(Error::Unsupported);
        }
        (Marker::Bullet, format!("{prefix}{bullet}{suffix}"), 1)
    } else if style.has_tag_name((TEXT, "list-level-style-number")) {
        let kind = style
            .attribute((STYLE, "num-format"))
            .ok_or(Error::Unsupported)?;
        let repeated = matches!(
            style.attribute((STYLE, "num-letter-sync")),
            Some("true" | "1")
        );
        let root = style.document().root_element();
        let version = root.attribute((OFFICE, "version")).unwrap_or_default();
        if repeated && matches!(kind, "a" | "A") && !synchronized(version) {
            return Err(Error::Unsupported);
        }
        let format = NUMBERS
            .iter()
            .chain(&[
                (NumberFormat::Decimal, ""),
                (NumberFormat::ChineseCounting, WORD_CHINESE),
            ])
            .find(|(_, raw)| *raw == kind)
            .map(|(f, _)| *f)
            .ok_or(Error::Unsupported)?;
        let count = style
            .attribute((TEXT, "display-levels"))
            .unwrap_or("1")
            .parse::<usize>()
            .map_err(|_| Error::Unsupported)?;
        if count == 0 || count > depth {
            return Err(Error::Unsupported);
        }
        let start = style
            .attribute((TEXT, "start-value"))
            .unwrap_or("1")
            .parse::<u32>()
            .map_err(|_| Error::Unsupported)?;
        (
            Marker::Number(format),
            if kind.is_empty() {
                format!("{prefix}{suffix}")
            } else {
                format!("{prefix}{}{suffix}", placeholders(depth, count))
            },
            start,
        )
    } else {
        return Err(Error::Unsupported);
    };
    let (suffix, indent, first_line) = properties(style)?;
    let child = |name| style.children().find(|n| n.has_tag_name((STYLE, name)));
    let place = child("list-level-properties");
    let align = place.and_then(|n| n.attribute((FO, "text-align")));
    let stop = place
        .and_then(|n| n.first_element_child())
        .filter(|_| suffix == ListSuffix::Tab)
        .and_then(|n| n.attribute((TEXT, "list-tab-stop-position")));
    let format = child("text-properties").map(super::super::properties::text_properties);
    Ok(ListLevel {
        tab: stop.map(signed).transpose()?.filter(|at| *at != indent),
        alignment: match align {
            Some("center") => Some(Alignment::Center),
            Some("end" | "right") => Some(Alignment::End),
            _ => None,
        },
        format: format.and_then(Result::ok).unwrap_or_default(),
        marker,
        pattern,
        start,
        restart_after: None,
        suffix,
        indent: Some(indent),
        first_line: Some(first_line),
    })
}

pub(in crate::odf) fn read(style: Node<'_, '_>) -> Result<Arc<[ListLevel]>> {
    if matches!(
        style.attribute((TEXT, "consecutive-numbering")),
        Some("1" | "true")
    ) {
        return Err(Error::Unsupported);
    }
    let mut levels = std::collections::BTreeMap::new();
    for node in style.children().filter(Node::is_element) {
        let depth = node
            .attribute((TEXT, "level"))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| (1..=9).contains(n))
            .ok_or(Error::Unsupported)?;
        if levels.insert(depth, level(node, depth)?).is_some() {
            return Err(Error::Unsupported);
        }
    }
    if levels.is_empty()
        || levels
            .last_key_value()
            .is_none_or(|(&n, _)| n != levels.len())
    {
        return Err(Error::Unsupported);
    }
    Ok(levels.into_values().collect::<Vec<_>>().into())
}

fn marker(level: &ListLevel, depth: usize) -> Result<(&'static str, String)> {
    if level.restart_after.is_some() {
        return Err(Error::Unrepresentable);
    }
    match level.marker {
        Marker::Bullet => {
            if level.pattern.chars().count() != 1 || level.start != 1 {
                return Err(Error::Unrepresentable);
            }
            Ok((
                "bullet",
                format!(r#"text:bullet-char="{}""#, escape(&level.pattern)?),
            ))
        }
        Marker::Number(_) if literal(level) => Ok((
            "number",
            format!(
                r#"style:num-format="" style:num-prefix="{}" text:start-value="{}""#,
                escape(&level.pattern)?,
                level.start
            ),
        )),
        Marker::Number(format) => {
            let code = NUMBERS
                .iter()
                .find(|(f, _)| *f == format)
                .map(|(_, raw)| *raw)
                .ok_or(Error::Unrepresentable)?;
            for count in (1..=depth).rev() {
                let token = placeholders(depth, count);
                if let Some((prefix, suffix)) = level.pattern.split_once(&token)
                    && !prefix.contains('%')
                    && !suffix.contains('%')
                {
                    let prefix = escape(prefix)?;
                    let suffix = escape(suffix)?;
                    return Ok((
                        "number",
                        format!(
                            r#"style:num-format="{code}" style:num-prefix="{prefix}" style:num-suffix="{suffix}" text:display-levels="{count}" text:start-value="{}""#,
                            level.start
                        ),
                    ));
                }
            }
            Err(Error::Unrepresentable)
        }
    }
}

pub(in crate::odf) fn xml(levels: &[ListLevel]) -> Result<String> {
    let mut xml = String::new();
    for (index, level) in levels.iter().enumerate() {
        let depth = index + 1;
        let align = match level.alignment {
            None | Some(Alignment::Start) => "",
            Some(Alignment::Center) => r#" fo:text-align="center""#,
            Some(Alignment::End) => r#" fo:text-align="end""#,
            Some(_) => return Err(Error::Unrepresentable),
        };
        if level.tab.is_some() && level.suffix != ListSuffix::Tab {
            return Err(Error::Unrepresentable);
        }
        let text = if level.format == eoc_model::Format::default() {
            String::new()
        } else {
            let attributes = super::super::properties::text_attributes(&level.format)?;
            let attributes = super::super::properties::text_xml_attributes(&attributes)?;
            format!("<style:text-properties{attributes}/>")
        };
        let (kind, attrs) = marker(level, depth)?;
        let indent = points(level.indent.unwrap_or_default());
        let first = points(level.first_line.unwrap_or_default());
        let suffix = match level.suffix {
            ListSuffix::Space => "space",
            ListSuffix::Nothing => "nothing",
            ListSuffix::Tab => "listtab",
        };
        let tab = if level.suffix == ListSuffix::Tab {
            let stop = points(level.tab.or(level.indent).unwrap_or_default());
            format!(r#" text:list-tab-stop-position="{stop}""#)
        } else {
            String::new()
        };
        xml.push_str(&format!(
            r#"<text:list-level-style-{kind} text:level="{depth}" {attrs}><style:list-level-properties text:list-level-position-and-space-mode="label-alignment"{align}><style:list-level-label-alignment text:label-followed-by="{suffix}"{tab} fo:margin-left="{indent}" fo:text-indent="{first}"/></style:list-level-properties>{text}</text:list-level-style-{kind}>"#
        ));
        if xml.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(xml)
}
