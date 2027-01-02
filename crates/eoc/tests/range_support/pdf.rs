//! A PDF reader that shares no code with the writer.
use std::collections::BTreeMap;

use super::scan;

#[path = "../../../eoc-export/tests/support/plain.rs"]
mod plain;

/// Page text, decoded from the glyph codes through each font's own character map.
pub fn printed(pdf: &[u8]) -> String {
    let pdf = plain::plain(pdf);
    let source: String = pdf.iter().map(|&b| char::from(b)).collect();
    let mut objects = BTreeMap::new();
    for part in source.split("\nendobj\n") {
        if let Some((head, body)) = part.split_once(" 0 obj\n") {
            let id = head.rsplit('\n').next().unwrap();
            objects.insert(id.parse::<usize>().unwrap(), body);
        }
    }
    let mut maps = BTreeMap::new();
    for (&id, body) in &objects {
        let Some((_, rest)) = body.split_once("/ToUnicode ") else {
            continue;
        };
        let map: usize = rest.split(' ').next().unwrap().parse().unwrap();
        let mut codes = BTreeMap::new();
        for line in objects[&map].lines() {
            let Some((code, text)) = line
                .strip_prefix('<')
                .and_then(|l| l.strip_suffix('>'))
                .and_then(|l| l.split_once("> <"))
                .filter(|(_, text)| text.len().is_multiple_of(4))
            else {
                continue;
            };
            let units: Vec<u16> = (0..text.len())
                .step_by(4)
                .map(|i| u16::from_str_radix(&text[i..i + 4], 16).unwrap())
                .collect();
            codes.insert(code, String::from_utf16(&units).unwrap());
        }
        maps.insert(id, codes);
    }
    let mut out = String::new();
    for body in objects.values() {
        let mut font = None;
        for line in body.lines() {
            if let Some(name) = line.strip_suffix(" 1 Tf") {
                let id = name.rsplit("/F").next().unwrap();
                font = Some(&maps[&id.parse::<usize>().unwrap()]);
            } else if let Some(code) = line.strip_suffix("> Tj") {
                out.push_str(&font.unwrap()[code.rsplit('<').next().unwrap()]);
            }
        }
    }
    out
}

/// Checks for hidden document data, then looks for the text on the pages and in the raw bytes.
pub fn check(pdf: &[u8], shown: &[&str], private: &[&str]) {
    assert!(pdf.starts_with(b"%PDF-1.7\n"));
    assert!(pdf.ends_with(b"%%EOF\n"));
    let count = |s: &[u8]| pdf.windows(s.len()).filter(|w| w == &s).count();
    assert_eq!(count(b"%%EOF"), 1);
    assert_eq!(count(b"startxref"), 1);
    let text = printed(pdf);
    let pdf = &plain::plain(pdf)[..];
    let count = |s: &[u8]| pdf.windows(s.len()).filter(|w| w == &s).count();
    for key in [
        "/Info",
        "/Metadata",
        "/EmbeddedFile",
        "/Filespec",
        "/Thumb",
        "/URI",
    ] {
        assert_eq!(count(key.as_bytes()), 0, "{key}");
    }
    for value in shown {
        assert!(text.contains(value), "{value} {text}");
    }
    for value in private {
        assert!(!text.contains(value), "{value}");
        assert_eq!(scan::find(pdf, value), None, "{value}");
    }
}
