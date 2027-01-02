//! ODF 1.4 Part 3 sections 20.190, 20.196, 20.364 to 20.381: underline, strike and capitals.
use eoc_model::{Format, Strike, Underline};

use super::{FO, Node, STYLE, TextAttributes};

/// Style, type and weight of each line. Words differ from a single line by their mode.
const LINES: [(Underline, [&str; 3]); 18] = [
    (Underline::None, ["none", "none", "auto"]),
    (Underline::Single, ["solid", "single", "auto"]),
    (Underline::Double, ["solid", "double", "auto"]),
    (Underline::Words, ["solid", "single", "auto"]),
    (Underline::Heavy, ["solid", "single", "bold"]),
    (Underline::Dotted, ["dotted", "single", "auto"]),
    (Underline::DottedHeavy, ["dotted", "single", "bold"]),
    (Underline::Dash, ["dash", "single", "auto"]),
    (Underline::DashHeavy, ["dash", "single", "bold"]),
    (Underline::DashLong, ["long-dash", "single", "auto"]),
    (Underline::DashLongHeavy, ["long-dash", "single", "bold"]),
    (Underline::DotDash, ["dot-dash", "single", "auto"]),
    (Underline::DotDashHeavy, ["dot-dash", "single", "bold"]),
    (Underline::DotDotDash, ["dot-dot-dash", "single", "auto"]),
    (
        Underline::DotDotDashHeavy,
        ["dot-dot-dash", "single", "bold"],
    ),
    (Underline::Wavy, ["wave", "single", "auto"]),
    (Underline::WavyHeavy, ["wave", "single", "bold"]),
    (Underline::WavyDouble, ["wave", "double", "auto"]),
];
const SKIP: &str = "skip-white-space";

pub(super) fn write(format: &Format, attrs: &mut TextAttributes) {
    let mut set = |key: &str, value: &str| {
        attrs.insert(key.to_owned(), value.to_owned());
    };
    if let Some(line) = format.underline
        && let Some((_, [style, kind, width])) = LINES.iter().find(|(known, _)| *known == line)
    {
        set("style:text-underline-style", style);
        if line != Underline::None {
            set("style:text-underline-type", kind);
            set("style:text-underline-width", width);
            let words = line == Underline::Words;
            let mode = if words { SKIP } else { "continuous" };
            set("style:text-underline-mode", mode);
        }
    }
    if let Some([r, g, b]) = format.underline_rgb {
        set(
            "style:text-underline-color",
            &format!("#{r:02X}{g:02X}{b:02X}"),
        );
    }
    match format.strike {
        None => {}
        Some(Strike::None) => set("style:text-line-through-style", "none"),
        Some(strike) => {
            let double = strike == Strike::Double;
            let kind = if double { "double" } else { "single" };
            set("style:text-line-through-style", "solid");
            set("style:text-line-through-type", kind);
        }
    }
    if let Some(all) = format.caps {
        set("fo:text-transform", if all { "uppercase" } else { "none" });
    }
    if let Some(small) = format.small_caps {
        set(
            "fo:font-variant",
            if small { "small-caps" } else { "normal" },
        );
    }
}

/// Reads what belongs here and returns the names of the attributes that it holds in full.
pub(super) fn read(props: Node<'_, '_>, format: &mut Format) -> Vec<&'static str> {
    let style = |name: &str| props.attribute((STYLE, name)).map(str::trim);
    let mut held = Vec::new();
    let kind = style("text-underline-type").unwrap_or("single");
    if let Some(name) = style("text-underline-style") {
        let words = style("text-underline-mode") == Some(SKIP);
        let given = style("text-underline-width").unwrap_or("auto");
        let width = if matches!(given, "bold" | "thick") {
            "bold"
        } else {
            "auto"
        };
        let same = |(line, [known, double, weight]): &&(Underline, [&str; 3])| {
            *known == name
                && (*line == Underline::None
                    || *double == kind
                        // No kind has both, so the second line counts more.
                        && (*weight == width || kind == "double")
                        && (*line == Underline::Words) == (words && name == "solid" && width == "auto"))
        };
        let found = LINES.iter().find(same).map(|(line, _)| *line);
        format.underline = if kind == "none" {
            Some(Underline::None)
        } else {
            found
        };
        if format.underline.is_some() {
            held.push("text-underline-style");
            held.push("text-underline-type");
            if words == (format.underline == Some(Underline::Words)) {
                held.push("text-underline-mode");
            }
            if matches!(given, "auto" | "normal" | "bold") {
                held.push("text-underline-width");
            }
        }
    }
    if let Some(color) = style("text-underline-color") {
        format.underline_rgb = super::direct::color(color);
        if format.underline_rgb.is_some() || color == "font-color" {
            held.push("text-underline-color");
        }
    }
    if let Some(name) = style("text-line-through-style") {
        let kind = style("text-line-through-type").unwrap_or("single");
        format.strike = Some(match (name, kind) {
            ("none", _) | (_, "none") => Strike::None,
            (_, "double") => Strike::Double,
            _ => Strike::Single,
        });
        if matches!(name, "none" | "solid") {
            held.extend(["text-line-through-style", "text-line-through-type"]);
        }
    }
    // Lower case and capitalized words have no property in the model.
    if let Some(value @ ("uppercase" | "none")) = props.attribute((FO, "text-transform")) {
        format.caps = Some(value == "uppercase");
        held.push("text-transform");
    }
    if let Some(value @ ("small-caps" | "normal")) = props.attribute((FO, "font-variant")) {
        format.small_caps = Some(value == "small-caps");
        held.push("font-variant");
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_strike_and_capital_returns_from_its_attributes() {
        let strikes = [
            None,
            Some(Strike::None),
            Some(Strike::Single),
            Some(Strike::Double),
        ];
        for (index, (line, _)) in LINES.iter().enumerate() {
            let format = Format {
                underline: Some(*line),
                underline_rgb: (index % 2 == 0).then_some([1, 2, 255]),
                strike: strikes[index % 4],
                caps: [None, Some(true), Some(false)][index % 3],
                small_caps: [Some(true), None][index % 2],
                ..Format::default()
            };
            let mut attrs = TextAttributes::new();
            write(&format, &mut attrs);
            let text: String = attrs.iter().map(|(k, v)| format!(" {k}=\"{v}\"")).collect();
            let text = format!("<p xmlns:style=\"{STYLE}\" xmlns:fo=\"{FO}\"{text}/>");
            let doc = roxmltree::Document::parse(&text).unwrap();
            let mut found = Format::default();
            let held = read(doc.root_element(), &mut found);
            assert_eq!(found, format, "{text}");
            for key in attrs.keys() {
                assert!(
                    held.contains(&key.split_once(':').unwrap().1),
                    "{key} {held:?}"
                );
            }
        }
    }

    /// LibreOffice and other writers leave out what the standard assumes.
    #[test]
    fn short_and_foreign_forms_are_read() {
        for (attrs, line) in [
            (r#"text-underline-style="solid""#, Underline::Single),
            (
                r#"text-underline-style="solid" s:text-underline-width="thick""#,
                Underline::Heavy,
            ),
            (
                r#"text-underline-style="solid" s:text-underline-type="double" s:text-underline-width="bold""#,
                Underline::Double,
            ),
            (
                r#"text-underline-style="none" s:text-underline-type="single""#,
                Underline::None,
            ),
            (
                r#"text-underline-style="wave" s:text-underline-mode="skip-white-space""#,
                Underline::Wavy,
            ),
        ] {
            let text = format!("<p xmlns:s=\"{STYLE}\" s:{attrs}/>");
            let doc = roxmltree::Document::parse(&text).unwrap();
            let mut found = Format::default();
            read(doc.root_element(), &mut found);
            assert_eq!(found.underline, Some(line), "{attrs}");
        }
    }
}
