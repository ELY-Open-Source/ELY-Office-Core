//! DrawingML of one conformance class in the markup of the other, as Excel 16.0.20625 saves it.
use crate::xml::{self, Edits};
use crate::{Conformance, Result};

const STRICT: &str = "http://purl.oclc.org/ooxml/";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/";
const YEAR: &str = "2006/";
const CHART_STYLE: &str = "http://schemas.microsoft.com/office/drawing/2012/chartStyle";

/// A namespace or relationship type of the standard. None when it is the same in both classes.
pub(crate) fn address(uri: &str, to: Conformance) -> Option<String> {
    let known = |family: &str, rest: &str| {
        matches!(family, "drawingml" | "spreadsheetml")
            || family == "officeDocument" && rest.starts_with("relationships")
    };
    match to {
        Conformance::Strict => {
            let (family, rest) = uri.strip_prefix(TRANSITIONAL)?.split_once('/')?;
            let rest = rest.strip_prefix(YEAR)?;
            known(family, rest).then(|| format!("{STRICT}{family}/{rest}"))
        }
        Conformance::Transitional => {
            let (family, rest) = uri.strip_prefix(STRICT)?.split_once('/')?;
            known(family, rest).then(|| format!("{TRANSITIONAL}{family}/{YEAR}{rest}"))
        }
    }
}

/// Settings that are thousandths of a percent in one class and a percentage in the other.
fn is_ratio(element: &str, name: &str) -> bool {
    match element {
        "tint" | "shade" | "alpha" | "alphaOff" | "alphaMod" | "hueMod" | "sat" | "satOff"
        | "satMod" | "lumOff" | "lumMod" | "red" | "redOff" | "redMod" | "green" | "greenOff"
        | "greenMod" | "blue" | "blueOff" | "blueMod" | "spcPct" | "buSzPct" => {
            matches!(name, "val" | "amt")
        }
        "lum" => matches!(name, "val" | "bright" | "contrast"),
        "gs" => name == "pos",
        "miter" => name == "lim",
        "rPr" | "defRPr" | "endParaRPr" => name == "baseline",
        "scrgbClr" => matches!(name, "r" | "g" | "b"),
        "hslClr" | "hsl" => matches!(name, "sat" | "lum"),
        "srcRect" | "fillRect" | "tileRect" | "fillToRect" => {
            matches!(name, "l" | "t" | "r" | "b")
        }
        "tile" | "outerShdw" | "xfrm" => matches!(name, "sx" | "sy"),
        "reflection" => matches!(name, "stA" | "stPos" | "endA" | "endPos" | "sx" | "sy"),
        "alphaModFix" => name == "amt",
        "alphaRepl" => name == "a",
        "alphaBiLevel" | "biLevel" => name == "thresh",
        "normAutofit" => matches!(name, "fontScale" | "lnSpcReduction"),
        "ds" => matches!(name, "d" | "sp"),
        "relOff" => matches!(name, "tx" | "ty"),
        "camera" => name == "zoom",
        _ => false,
    }
}

fn ratio(value: &str, to: Conformance) -> Option<String> {
    let value = value.trim();
    match to {
        Conformance::Strict => {
            let thousandths: i64 = value.parse().ok()?;
            let sign = if thousandths < 0 { "-" } else { "" };
            let (whole, part) = (
                thousandths.unsigned_abs() / 1000,
                thousandths.unsigned_abs() % 1000,
            );
            let part = format!("{part:03}");
            let part = part.trim_end_matches('0');
            let point = if part.is_empty() { "" } else { "." };
            Some(format!("{sign}{whole}{point}{part}%"))
        }
        Conformance::Transitional => {
            let percent: f64 = value.strip_suffix('%')?.trim().parse().ok()?;
            let thousandths = (percent * 1000.).round();
            (thousandths.abs() <= f64::from(i32::MAX)).then(|| format!("{thousandths:.0}"))
        }
    }
}

/// The attributes of a start tag with the places of their values, namespace declarations included.
fn attributes(tag: &str) -> Vec<(&str, std::ops::Range<usize>)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(equals) = tag[at..].find(['=', '>']).map(|n| at + n) {
        if tag.as_bytes()[equals] == b'>' {
            break;
        }
        let name = tag[at..equals].split_ascii_whitespace().last();
        let Some(open) = tag[equals..].find(['"', '\'']).map(|n| equals + n) else {
            break;
        };
        let quote = char::from(tag.as_bytes()[open]);
        let Some(close) = tag[open + 1..].find(quote).map(|n| open + 1 + n) else {
            break;
        };
        found.push((name.unwrap_or_default(), open + 1..close));
        at = close + 1;
    }
    found
}

pub(crate) fn translate(source: &str, to: Conformance) -> Result<String> {
    let doc = xml::parse(source)?;
    let mut edits = Edits::default();
    for node in doc.descendants().filter(|node| node.is_element()) {
        let start = node.range().start;
        let name = node.tag_name();
        let drawn = [Conformance::Strict, Conformance::Transitional]
            .iter()
            .any(|class| name.namespace() == Some(class.drawing()))
            || name.namespace() == Some(CHART_STYLE);
        for (key, place) in attributes(&source[node.range()]) {
            let value = &source[start + place.start..start + place.end];
            let changed = if drawn && is_ratio(name.name(), key) {
                ratio(value, to)
            } else {
                address(value, to)
            };
            if let Some(changed) = changed {
                edits.replace(start + place.start..start + place.end, changed);
            }
        }
    }
    edits.apply(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Conformance::{Strict, Transitional};

    #[test]
    fn markup_changes_its_class_as_in_excel_and_back() -> Result<()> {
        let transitional = concat!(
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" "#,
            r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
            r#"<a:graphicData uri='http://schemas.openxmlformats.org/drawingml/2006/chart'/>"#,
            r#"<cx:chart xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" "#,
            r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId1"/>"#,
            r#"<a:gs pos="50000"><a:schemeClr val="accent1"><a:lumMod val="65000"/><a:lumOff val="33333"/>"#,
            r#"<a:hueOff val="60000"/></a:schemeClr></a:gs><a:defRPr sz="900" baseline="-25000"/>"#,
            r#"<a:t>http://schemas.openxmlformats.org/drawingml/2006/main 65%</a:t></xdr:wsDr>"#,
        );
        let strict = concat!(
            r#"<xdr:wsDr xmlns:xdr="http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing" "#,
            r#"xmlns:a="http://purl.oclc.org/ooxml/drawingml/main">"#,
            r#"<a:graphicData uri='http://purl.oclc.org/ooxml/drawingml/chart'/>"#,
            r#"<cx:chart xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" "#,
            r#"xmlns:r="http://purl.oclc.org/ooxml/officeDocument/relationships" r:id="rId1"/>"#,
            r#"<a:gs pos="50%"><a:schemeClr val="accent1"><a:lumMod val="65%"/><a:lumOff val="33.333%"/>"#,
            r#"<a:hueOff val="60000"/></a:schemeClr></a:gs><a:defRPr sz="900" baseline="-25%"/>"#,
            r#"<a:t>http://schemas.openxmlformats.org/drawingml/2006/main 65%</a:t></xdr:wsDr>"#,
        );
        assert_eq!(translate(transitional, Strict)?, strict);
        assert_eq!(translate(strict, Transitional)?, transitional);
        assert_eq!(translate(strict, Strict)?, strict);
        Ok(())
    }

    #[test]
    fn package_addresses_stay() {
        for uri in [
            "http://schemas.openxmlformats.org/package/2006/relationships",
            "http://schemas.openxmlformats.org/markup-compatibility/2006",
            "http://schemas.microsoft.com/office/2014/relationships/chartEx",
        ] {
            assert_eq!(address(uri, Strict), None, "{uri}");
        }
    }
}
