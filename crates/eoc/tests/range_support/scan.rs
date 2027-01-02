//! Reads finished bytes without any EOC reader.
use std::io::{Cursor, Read};

use zip::ZipArchive;

fn forms(value: &str) -> Vec<Vec<u8>> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let hex = |upper: bool| {
        units
            .iter()
            .map(|u| {
                if upper {
                    format!("{u:04X}")
                } else {
                    format!("{u:04x}")
                }
            })
            .collect::<String>()
            .into_bytes()
    };
    let escape = |radix: u32| {
        value
            .chars()
            .map(|c| match radix {
                16 => format!("&#x{:x};", u32::from(c)),
                _ => format!("&#{};", u32::from(c)),
            })
            .collect::<String>()
            .into_bytes()
    };
    vec![
        value.as_bytes().to_vec(),
        units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        units.iter().flat_map(|u| u.to_be_bytes()).collect(),
        hex(true),
        hex(false),
        escape(16),
        escape(10),
    ]
}

// Text split over runs only shows up once the markup between the characters is gone.
fn stripped(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut tag = false;
    for &byte in data {
        match byte {
            b'<' => tag = true,
            b'>' => tag = false,
            _ if !tag => out.push(byte),
            _ => {}
        }
    }
    out
}

fn contains(data: &[u8], value: &str) -> bool {
    let has = |data: &[u8], form: &[u8]| data.windows(form.len()).any(|w| w == form);
    let text = stripped(data);
    forms(value)
        .iter()
        .any(|form| has(data, form) || has(&text, form))
}

/// The path of the first place that holds the value, through nested archives.
pub fn find(bytes: &[u8], value: &str) -> Option<String> {
    if contains(bytes, value) {
        return Some("raw".into());
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    if contains(archive.comment(), value) {
        return Some("comment".into());
    }
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name.contains(value)
            || contains(file.comment().as_bytes(), value)
            || file.extra_data().is_some_and(|d| contains(&d, value))
        {
            return Some(name);
        }
        drop(file);
        if let Some(inner) = find(&data, value) {
            return Some(format!("{name}/{inner}"));
        }
    }
    None
}

/// Checks the archive has nothing before, after or between its entries, then looks for each value.
pub fn absent(bytes: &[u8], values: &[&str]) {
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    assert_eq!(&bytes[end + 20..], [0, 0]);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert!(archive.comment().is_empty());
    for i in 0..archive.len() {
        let file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().to_ascii_lowercase();
        assert!(!name.contains("thumbnail"), "{name}");
    }
    for value in values {
        assert_eq!(find(bytes, value), None, "{value}");
    }
}

/// PowerPoint refuses a presentation in which two masters or layouts share a number.
#[allow(dead_code)]
pub fn own_numbers(bytes: &[u8]) {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut text = String::new();
        if !name.ends_with(".xml") || file.read_to_string(&mut text).is_err() {
            continue;
        }
        for tag in ["sldMasterId ", "sldLayoutId "] {
            for entry in text.split(tag).skip(1) {
                let entry = format!(" {}", entry.split('>').next().unwrap());
                let id = entry.split(" id=\"").nth(1).unwrap();
                let id = id.split('"').next().unwrap();
                assert!(seen.insert(id.to_owned()), "{name} repeats {id}");
            }
        }
    }
}

/// A PNG with a text chunk, built from stored blocks so its pixels stay readable in the file.
#[allow(dead_code)]
pub fn png(width: u32, height: u32, pixels: &[[u8; 4]], secret: &str) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        !data.iter().fold(u32::MAX, |mut crc, &byte| {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
            }
            crc
        })
    }
    let mut raw = Vec::new();
    for row in pixels.chunks(width as usize) {
        raw.push(0);
        raw.extend(row.iter().flatten());
    }
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &v| {
        let a = (a + u32::from(v)) % 65_521;
        (a, (b + a) % 65_521)
    });
    let size = raw.len() as u16;
    let mut data = vec![0x78, 0x01, 1];
    data.extend(size.to_le_bytes());
    data.extend((!size).to_le_bytes());
    data.extend(raw);
    data.extend(((b << 16) | a).to_be_bytes());
    let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
    header.extend([8, 6, 0, 0, 0]);
    let text = [b"Author\0", secret.as_bytes()].concat();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (tag, data) in [
        (b"IHDR", header),
        (b"tEXt", text),
        (b"IDAT", data),
        (b"IEND", Vec::new()),
    ] {
        let body = [tag.as_slice(), &data].concat();
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    out
}
