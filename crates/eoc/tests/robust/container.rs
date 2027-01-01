use std::io::{Cursor, Read, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub type Parts = Vec<(String, Vec<u8>)>;

const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn zip(parts: &[(String, Vec<u8>)], deflate: bool) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        let method = if deflate && name != "mimetype" {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        out.start_file(
            name.as_str(),
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

pub fn unzip(bytes: &[u8]) -> Option<Parts> {
    let mut source = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut parts = Vec::new();
    let mut total = 0;
    for index in 0..source.len() {
        let mut file = source.by_index(index).ok()?;
        let name = file.name().ok()?.into_owned();
        let mut data = Vec::new();
        file.by_ref().take(4 << 20).read_to_end(&mut data).ok()?;
        total += data.len();
        if total > 8 << 20 || parts.iter().any(|(other, _)| *other == name) {
            return None;
        }
        parts.push((name, data));
    }
    Some(parts)
}

pub fn cfb(streams: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    for (name, data) in streams {
        file.create_stream(name).unwrap().write_all(data).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}

pub fn uncfb(bytes: &[u8]) -> Option<Parts> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes)).ok()?;
    let names: Vec<_> = file
        .walk()
        .filter(|entry| entry.is_stream() && entry.path().components().count() == 2)
        .map(|entry| entry.name().to_owned())
        .collect();
    let mut streams = Vec::new();
    for name in names {
        let mut data = Vec::new();
        file.open_stream(&name).ok()?.read_to_end(&mut data).ok()?;
        streams.push((name, data));
    }
    Some(streams)
}

pub fn relationships(rows: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut out = format!(r#"<Relationships xmlns="{PACKAGE}/relationships">"#);
    for (id, kind, target) in rows {
        let mode = if target.contains("://") {
            r#" TargetMode="External""#
        } else {
            ""
        };
        out.push_str(&format!(
            r#"<Relationship Id="{id}" Type="{kind}" Target="{}"{mode}/>"#,
            escape(target)
        ));
    }
    out.push_str("</Relationships>");
    out.into_bytes()
}

// Each item is a part name, its content type and its bytes. An empty type leaves the part to a default.
pub fn office(items: Vec<(String, String, Vec<u8>)>, deflate: bool) -> Vec<u8> {
    let mut types = format!(
        r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#
    );
    let mut parts = vec![(String::new(), Vec::new())];
    for (name, kind, data) in items {
        if !kind.is_empty() {
            types.push_str(&format!(
                r#"<Override PartName="/{name}" ContentType="{kind}"/>"#
            ));
        }
        parts.push((name, data));
    }
    types.push_str("</Types>");
    parts[0] = ("[Content_Types].xml".into(), types.into_bytes());
    zip(&parts, deflate)
}
