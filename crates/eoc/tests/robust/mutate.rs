use std::ops::Range;

use super::container::{cfb, uncfb, unzip, zip};
use super::rng::Rng;

const VALUES: [&str; 30] = [
    "",
    "0",
    "-1",
    "1",
    "2",
    "255",
    "256",
    "65535",
    "65536",
    "1048576",
    "1048577",
    "2147483647",
    "-2147483648",
    "4294967295",
    "18446744073709551616",
    "1e308",
    "-0.0",
    "NaN",
    "INF",
    "true",
    "false",
    "A1",
    "XFD1048576",
    "XFE1",
    "A1:A1048577",
    "#REF!",
    "9999999cm",
    "100%",
    "../x",
    "rId1",
];

fn slot(rng: &mut Rng, len: usize) -> usize {
    rng.below(len + 1)
}

fn range(rng: &mut Rng, len: usize) -> Range<usize> {
    let start = rng.below(len);
    start..start + 1 + rng.below((len - start).min(64))
}

// Length, count and offset fields are little-endian in every binary format here, except in TIFF, PNG and fonts.
fn binary(rng: &mut Rng, data: &mut Vec<u8>) {
    if data.is_empty() {
        data.extend(rng.bytes(8));
        return;
    }
    match rng.below(7) {
        0 => {
            let at = rng.below(data.len());
            data[at] ^= 1 << rng.below(8);
        }
        1 | 2 => {
            let width = [1, 2, 4, 8][rng.below(4)];
            let at = rng.below(data.len()) / width * width;
            let old = data[at..]
                .iter()
                .take(8)
                .rev()
                .fold(0, |n, &b| n << 8 | u64::from(b));
            let value = match rng.below(8) {
                0 => 0,
                1 => 1,
                2 => u64::MAX,
                3 => u64::MAX >> 1,
                4 => 0x7fff_ffff_7fff_7fff,
                5 => old.wrapping_add(1),
                6 => old.wrapping_sub(1),
                _ => data.len() as u64,
            };
            let mut bytes = value.to_le_bytes();
            if rng.one_in(3) {
                bytes[..width].reverse();
            }
            for (target, byte) in data[at..].iter_mut().zip(&bytes[..width]) {
                *target = *byte;
            }
        }
        3 => {
            let keep = rng.below(data.len());
            data.truncate(keep);
        }
        4 => {
            let cut = range(rng, data.len());
            data.drain(cut);
        }
        5 => {
            let copy = data[range(rng, data.len())].to_vec();
            let at = slot(rng, data.len());
            data.splice(at..at, copy);
        }
        _ => {
            let len = 1 + rng.below(16);
            let noise = rng.bytes(len);
            let at = slot(rng, data.len());
            data.splice(at..at, noise);
        }
    }
}

fn tags(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('<') {
        let start = at + open;
        let Some(close) = text[start..].find('>') else {
            break;
        };
        at = start + close + 1;
        found.push(start..at);
    }
    found
}

fn element(text: &str, tags: &[Range<usize>], first: usize) -> Range<usize> {
    let mut depth = 0;
    for tag in &tags[first..] {
        let body = &text[tag.clone()];
        if body.starts_with("</") {
            depth -= 1;
        } else if !body.ends_with("/>") && !body.starts_with("<?") && !body.starts_with("<!") {
            depth += 1;
        }
        if depth <= 0 {
            return tags[first].start..tag.end;
        }
    }
    tags[first].clone()
}

fn attributes(text: &str, tag: &Range<usize>) -> Vec<Range<usize>> {
    let quotes: Vec<_> = text[tag.clone()]
        .match_indices('"')
        .map(|(at, _)| tag.start + at)
        .collect();
    quotes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[a, b]| a + 1..b)
        .collect()
}

fn markup(rng: &mut Rng, text: &mut String) {
    let tags = tags(text);
    if tags.is_empty() {
        return plain(rng, text);
    }
    let index = rng.below(tags.len());
    let target = element(text, &tags, index);
    match rng.below(9) {
        0 => text.replace_range(target, ""),
        1 => {
            let copy = text[target.clone()].to_owned();
            text.insert_str(target.end, &copy);
        }
        2 => {
            let other = rng.below(tags.len());
            let copy = text[element(text, &tags, other)].to_owned();
            text.insert_str(target.start, &copy);
        }
        3..=5 => {
            let holders: Vec<_> = tags.iter().flat_map(|tag| attributes(text, tag)).collect();
            if holders.is_empty() {
                return text.replace_range(target, "");
            }
            let value = holders[rng.below(holders.len())].clone();
            let new = if rng.one_in(3) {
                text[holders[rng.below(holders.len())].clone()].to_owned()
            } else {
                rng.pick(&VALUES).to_owned()
            };
            text.replace_range(value, &new);
        }
        6 => {
            let after = tags[index].end;
            let stop = text[after..].find('<').map_or(text.len(), |at| after + at);
            let new = rng.pick(&VALUES);
            text.replace_range(after..stop, new);
        }
        7 => {
            let copies = 1 << (1 + rng.below(7));
            let copy = text[target.clone()].to_owned();
            if copy.len() * copies < 1 << 18 {
                text.replace_range(target, &copy.repeat(copies));
            }
        }
        _ => {
            let depth = 1 << (1 + rng.below(10));
            let tag = &text[tags[index].clone()];
            if tag.ends_with("/>") || tag.starts_with("</") || tag.starts_with("<?") {
                return;
            }
            let name = tag[1..tag.len() - 1]
                .split_whitespace()
                .next()
                .unwrap_or("x");
            let (open, close) = (format!("<{name}>"), format!("</{name}>"));
            let at = tags[index].end;
            text.insert_str(at, &(open.repeat(depth) + &close.repeat(depth)));
        }
    }
}

fn boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut kind = 0;
    for (at, c) in text.char_indices() {
        let next = match c {
            c if c.is_ascii_digit() => 1,
            c if c.is_alphabetic() => 2,
            c if c.is_whitespace() => 3,
            _ => 4,
        };
        if at > 0 && (next != kind || next == 4) {
            found.push(start..at);
            start = at;
        }
        kind = next;
    }
    if start < text.len() {
        found.push(start..text.len());
    }
    found
}

fn plain(rng: &mut Rng, text: &mut String) {
    let tokens = tokens(text);
    if tokens.is_empty() {
        text.push_str(rng.pick(&VALUES));
        return;
    }
    let token = tokens[rng.below(tokens.len())].clone();
    let other = tokens[rng.below(tokens.len())].clone();
    match rng.below(7) {
        0 => text.replace_range(token, ""),
        1 => {
            let copy = text[other].to_owned();
            text.insert_str(token.start, &copy);
        }
        2 => {
            let copy = text[other].to_owned();
            text.replace_range(token, &copy);
        }
        3 => text.replace_range(token, rng.pick(&VALUES)),
        4 => {
            let copies = 1 << (1 + rng.below(9));
            let copy = text[token.clone()].to_owned();
            if copy.len() * copies < 1 << 16 {
                text.insert_str(token.end, &copy.repeat(copies));
            }
        }
        5 => {
            let at = boundary(text, rng.below(text.len()));
            text.truncate(at);
        }
        _ => {
            let symbol = rng.pick(&[
                "(", ")", "{", "}", "\\", "\"", "'", ",", ":", "[", "]", "\0", "\u{feff}",
                "\u{ffff}", "\r", "\n",
            ]);
            text.insert_str(token.start, symbol);
        }
    }
}

fn package(rng: &mut Rng, data: &mut Vec<u8>, compound: bool) {
    let opened = if compound { uncfb(data) } else { unzip(data) };
    let Some(mut parts) = opened.filter(|parts| !parts.is_empty()) else {
        return binary(rng, data);
    };
    let index = rng.below(parts.len());
    match rng.below(16) {
        0 => {
            parts.remove(index);
        }
        1 => {
            let other = rng.below(parts.len());
            parts[index].1 = parts[other].1.clone();
        }
        2 => return binary(rng, data),
        3 => {
            let old = parts[index].0.as_str();
            let name = match rng.below(5) {
                0 => format!("../{old}"),
                1 => format!("/{old}"),
                2 => old.to_uppercase(),
                3 => format!("{old}/"),
                _ => format!("{old}x"),
            };
            if compound && name.contains('/') {
                return binary(rng, data);
            }
            if parts.iter().all(|(other, _)| *other != name) {
                parts[index].0 = name;
            }
        }
        _ => step(rng, &mut parts[index].1),
    }
    *data = if compound {
        cfb(&parts)
    } else {
        zip(&parts, rng.one_in(2))
    };
}

// The input's own bytes choose the grammar, so the same step serves seeded runs and libFuzzer.
pub fn step(rng: &mut Rng, data: &mut Vec<u8>) {
    if data.starts_with(b"PK\x03\x04") {
        return package(rng, data, false);
    }
    if data.starts_with(b"\xd0\xcf\x11\xe0") {
        return package(rng, data, true);
    }
    match String::from_utf8(std::mem::take(data)) {
        Ok(mut text) if !text.contains('\0') && !rng.one_in(12) => {
            if text.trim_start().starts_with('<') {
                markup(rng, &mut text);
            } else {
                plain(rng, &mut text);
            }
            *data = text.into_bytes();
        }
        Ok(text) => {
            *data = text.into_bytes();
            binary(rng, data);
        }
        Err(error) => {
            *data = error.into_bytes();
            binary(rng, data);
        }
    }
}
