//! The styles that PowerPoint draws without a definition in the file. Nothing else depends on them.
use std::collections::BTreeMap;
use std::sync::LazyLock;

use eoc_model::{BorderStyle, ChartColor, ColorChange, ColorSource};

use super::{Edge, PARTS, Paint, TableStyle};
use crate::slides::design::color_slot;

pub(super) fn find(id: &str) -> Option<&'static TableStyle> {
    static STYLES: LazyLock<BTreeMap<String, TableStyle>> =
        LazyLock::new(|| parse(include_str!("../../table_styles.txt")).unwrap_or_default());
    STYLES.get(id)
}

/// The short form that `bench/office/powerpoint_table_styles.py` describes.
fn parse(list: &str) -> Option<BTreeMap<String, TableStyle>> {
    let mut styles = BTreeMap::new();
    let mut lines = list.lines().peekable();
    while lines.peek().is_some() {
        let mut ids = Vec::new();
        while let Some(line) = lines.next_if(|line| line.starts_with('@')) {
            let (id, accent) = line[1..].split_once(' ')?;
            ids.push((id, accent.parse::<usize>().ok()?));
        }
        let mut parts = Vec::new();
        while let Some(line) = lines.next_if(|line| !line.starts_with('@')) {
            parts.push(line);
        }
        for (id, accent) in ids {
            let mut style = TableStyle::default();
            for line in &parts {
                style.add(line, accent)?;
            }
            styles.insert(id.to_owned(), style);
        }
    }
    Some(styles)
}

fn short_color(text: &str, accent: usize) -> Option<ChartColor> {
    let mut words = text.split('/');
    let name = match words.next()? {
        "accent" => format!("accent{accent}"),
        "accent+1" => format!("accent{}", accent + 1),
        name => name.to_owned(),
    };
    let changes = words.map(|word| {
        let digits = word.find(|c: char| c.is_ascii_digit())?;
        let amount = word[digits..].parse().ok()?;
        match &word[..digits] {
            "alpha" => Some(ColorChange::Alpha(amount)),
            "shade" => Some(ColorChange::Shade(amount)),
            "tint" => Some(ColorChange::Tint(amount)),
            _ => None,
        }
    });
    Some(ChartColor {
        source: ColorSource::Theme(color_slot(&name)?),
        changes: changes.collect::<Option<_>>()?,
    })
}

fn short_paint(text: &str, accent: usize) -> Option<Paint> {
    Some(match text.strip_prefix('#') {
        _ if text == "-" => Paint::None,
        Some(listed) => {
            let (index, color) = listed.split_once(':')?;
            Paint::Listed(index.parse().ok()?, short_color(color, accent)?)
        }
        None => Paint::Own(short_color(text, accent)?),
    })
}

fn short_edge(text: &str, accent: usize) -> Option<Edge> {
    let (width, paint) = match text.split_once(':') {
        Some((width, paint)) if !width.starts_with('#') => (Some(width), paint),
        _ => (None, text),
    };
    let single = width.map(|width| width.trim_end_matches('d'));
    Some(Edge {
        paint: short_paint(paint, accent)?,
        width: single.map(str::parse).transpose().ok()?,
        style: if single == width {
            BorderStyle::Single
        } else {
            BorderStyle::Double
        },
    })
}

impl TableStyle {
    fn add(&mut self, line: &str, accent: usize) -> Option<()> {
        let mut words = line.split(' ');
        let name = words.next()?;
        if name == "ground" {
            let fill = words.next()?.strip_prefix("fill=")?;
            self.ground = Some(short_paint(fill, accent)?);
            self.effect = words.next()?.strip_prefix("effect=")?.parse().ok()?;
            return Some(());
        }
        let part = &mut self.parts[PARTS.iter().position(|part| *part == name)?];
        for word in words {
            match word.split_once('=') {
                None if word == "b" => part.bold = Some(true),
                None if word == "i" => part.italic = Some(true),
                None => return None,
                Some(("text", color)) => part.color = Some(short_color(color, accent)?),
                Some(("fill", paint)) => part.fill = Some(short_paint(paint, accent)?),
                Some((sides, edge)) => {
                    let edge = short_edge(edge, accent)?;
                    for side in sides.chars() {
                        part.edges["lrtbhv".find(side)?] = Some(edge.clone());
                    }
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slides::design::style::table::PLAIN;

    #[test]
    fn all_styles_are_read_and_the_plain_one_has_no_look() {
        let styles = parse(include_str!("../../table_styles.txt")).unwrap();
        assert_eq!(styles.len(), 74);
        let parts = &styles[PLAIN].parts;
        let mut lines = parts[0].edges.iter().flatten();
        assert!(lines.all(|line| line.paint == Paint::None));
        assert_eq!(parts[0].fill, Some(Paint::None));
        assert!(parts[1..].iter().all(|part| *part == Default::default()));
    }
}
