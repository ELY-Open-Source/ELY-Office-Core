use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};

use eoc::model::{Crop, DocumentId, Drawing, Object, Picture, Shape, Snapshot};
use eoc::render::{
    ImageError, ImageFormat, ImageNotice, decode_image, decode_picture, picture_data,
};
use eoc::{Conformance, FileError, FileFormat, Input, OdfVersion, SaveTarget, Session};
use eoc_io::Result;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const ALT: &str = "27 & <1>";

const ENTRY_COUNT: u16 = 14;
const IFD_SIZE: u32 = 2 + 12 * ENTRY_COUNT as u32 + 4;
const SECOND_IFD: u32 = 8 + IFD_SIZE;
const RESOLUTION: u32 = SECOND_IFD + IFD_SIZE;
const FIRST_STRIP: u32 = RESOLUTION + 16;
const SECOND_STRIP: u32 = FIRST_STRIP + 6;

// Classic little-endian TIFF. The landscape strip is raw, the portrait strip uses PackBits.
fn two_pages(second: [u8; 6]) -> Vec<u8> {
    let mut bytes = b"II*\0\x08\0\0\0".to_vec();
    for (page, width, height, compression, offset, orientation, size, next) in [
        (0u32, 3u32, 2u32, 1u32, FIRST_STRIP, 1u32, 6u32, SECOND_IFD),
        (1, 2, 3, 32773, SECOND_STRIP, 2, 9, 0),
    ] {
        bytes.extend(ENTRY_COUNT.to_le_bytes());
        for (tag, kind, value) in [
            (256u16, 4u16, width),
            (257, 4, height),
            (258, 3, 8),
            (259, 3, compression),
            (262, 3, 1),
            (273, 4, offset),
            (274, 3, orientation),
            (277, 3, 1),
            (278, 4, height),
            (279, 4, size),
            (282, 5, RESOLUTION),
            (283, 5, RESOLUTION + 8),
            (296, 3, 2),
            (297, 3, page | (2 << 16)),
        ] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            let count = if tag == 297 { 2u32 } else { 1 };
            bytes.extend(count.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(next.to_le_bytes());
    }
    assert_eq!(bytes.len(), RESOLUTION as usize);
    for value in [300u32, 1, 150, 1] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend([1, 2, 3, 4, 5, 6]);
    assert_eq!(bytes.len(), SECOND_STRIP as usize);
    for &[a, b] in second.as_chunks::<2>().0 {
        bytes.extend([1, a, b]);
    }
    bytes
}

fn check_directories(picture: &Picture, source: &[u8], second: [u8; 6]) -> Result<()> {
    let bytes = picture.data.bytes();
    assert_eq!(bytes, source);
    assert_eq!((picture.data.width_px(), picture.data.height_px()), (3, 2));
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(number(4), 8);
    assert_eq!(number(SECOND_IFD as usize - 4), SECOND_IFD);
    assert_eq!(number(RESOLUTION as usize - 4), 0);
    let first = decode_picture(&picture.data)?;
    let next = decode_image(bytes, 1)?;
    for (index, image, size) in [(0, &first, (3, 2)), (1, &next, (2, 3))] {
        assert_eq!(image.format, ImageFormat::Tiff);
        assert_eq!((image.page_index, image.page_count), (index, 2));
        assert_eq!((image.page.width, image.page.height), size);
        assert_eq!(
            image.notice(),
            Some(ImageNotice::PageSubset {
                current: index + 1,
                total: 2
            })
        );
    }
    // Orientation 2 reverses each row of the portrait page.
    let expected: Vec<_> = second
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[a, b]| [b, b, b, 255, a, a, a, 255])
        .collect();
    assert_eq!(next.page.rgba, expected);
    assert_eq!(decode_image(bytes, 2), Err(ImageError::InvalidPage));
    Ok(())
}

fn xml(bytes: &[u8]) -> roxmltree::Document<'_> {
    roxmltree::Document::parse(str::from_utf8(bytes).unwrap()).unwrap()
}

fn media_paths(session: &Session<'_>, id: DocumentId, format: FileFormat) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    let directory = match format {
        FileFormat::Docx(class) | FileFormat::Pptx(class) => {
            let (part, links, dir) = if matches!(format, FileFormat::Docx(_)) {
                (
                    "word/document.xml",
                    "word/_rels/document.xml.rels",
                    "word/media/",
                )
            } else {
                (
                    "ppt/slides/slide1.xml",
                    "ppt/slides/_rels/slide1.xml.rels",
                    "ppt/media/",
                )
            };
            let (drawing, rel) = match class {
                Conformance::Strict => (
                    "http://purl.oclc.org/ooxml/drawingml/main",
                    "http://purl.oclc.org/ooxml/officeDocument/relationships",
                ),
                Conformance::Transitional => (
                    "http://schemas.openxmlformats.org/drawingml/2006/main",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                ),
            };
            let body = xml(session.part(id, part)?);
            let relationships = xml(session.part(id, links)?);
            let types = xml(session.part(id, "[Content_Types].xml")?);
            let image_type = format!("{rel}/image");
            for blip in body
                .descendants()
                .filter(|n| n.has_tag_name((drawing, "blip")))
            {
                assert!(!blip.has_attribute((rel, "link")));
                let key = blip.attribute((rel, "embed")).unwrap();
                let mut found = relationships.root_element().children().filter(|n| {
                    n.has_tag_name((RELS, "Relationship")) && n.attribute("Id") == Some(key)
                });
                let link = found.next().unwrap();
                assert!(found.next().is_none());
                assert_eq!(link.attribute("Type"), Some(image_type.as_str()));
                assert_eq!(
                    link.attribute("TargetMode").unwrap_or("Internal"),
                    "Internal"
                );
                let target = link.attribute("Target").unwrap();
                let mut declarations = types.root_element().children().filter(|n| {
                    n.has_tag_name((TYPES, "Override")) && n.attribute("PartName") == Some(target)
                });
                assert_eq!(
                    declarations.next().unwrap().attribute("ContentType"),
                    Some("image/tiff")
                );
                assert!(declarations.next().is_none());
                paths.push(target.strip_prefix('/').unwrap().to_owned());
            }
            dir
        }
        FileFormat::Odt(_) | FileFormat::Odp(_) => {
            let content = xml(session.part(id, "content.xml")?);
            let manifest = xml(session.part(id, "META-INF/manifest.xml")?);
            for image in content
                .descendants()
                .filter(|n| n.has_tag_name((DRAW, "image")))
            {
                assert_eq!(image.attribute((XLINK, "show")), Some("embed"));
                let path = image.attribute((XLINK, "href")).unwrap();
                let mut entries = manifest.root_element().children().filter(|n| {
                    n.has_tag_name((MANIFEST, "file-entry"))
                        && n.attribute((MANIFEST, "full-path")) == Some(path)
                });
                assert_eq!(
                    entries.next().unwrap().attribute((MANIFEST, "media-type")),
                    Some("image/tiff")
                );
                assert!(entries.next().is_none());
                paths.push(path.to_owned());
            }
            "Pictures/"
        }
        _ => unreachable!(),
    };
    assert!(
        paths
            .iter()
            .all(|s| s.starts_with(directory) && s.ends_with(".tif"))
    );
    let stored: BTreeSet<_> = session
        .parts(id)?
        .map(|p| p.name)
        .filter(|p| p.starts_with(directory))
        .collect();
    assert_eq!(stored, paths.iter().map(String::as_str).collect());
    Ok(paths)
}

fn reopen(
    session: &mut Session<'_>,
    format: FileFormat,
    edited: &Snapshot,
) -> Result<(Snapshot, Vec<String>)> {
    let bytes = session.encode(edited, SaveTarget::NewFile)?;
    let id = session.open_bytes(&bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let snapshot = session.document(id)?.snapshot()?;
    let model = snapshot.model();
    assert_eq!(model.order().len(), edited.model().order().len());
    let paths = media_paths(session, id, format)?;
    let mut images = paths.iter();
    for (&old, &new) in edited.model().order().iter().zip(model.order()) {
        let object = model.object(new)?;
        assert_eq!(object, edited.model().object(old)?);
        if let Object::Drawing(Drawing {
            shape: Shape::Picture(p),
            ..
        }) = object
        {
            assert_eq!(p.alt_text, ALT);
            assert_eq!(session.part(id, images.next().unwrap())?, p.data.bytes());
        }
    }
    assert!(images.next().is_none());
    Ok((snapshot, paths))
}

fn image(snapshot: &Snapshot, index: usize) -> Result<&Picture> {
    let id = snapshot.model().order()[index];
    let Object::Drawing(Drawing {
        shape: Shape::Picture(picture),
        ..
    }) = snapshot.model().object(id)?
    else {
        unreachable!()
    };
    Ok(picture)
}

fn cyclic_second_directory(bytes: &[u8], path: &str) -> Result<Vec<u8>> {
    let mut input = ZipArchive::new(Cursor::new(bytes))?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    output.set_raw_comment(input.comment().into())?;
    for index in 0..input.len() {
        let mut file = input.by_index(index)?;
        if file.name()? != path {
            output.raw_copy_file(file)?;
            continue;
        }
        let mut source = Vec::new();
        file.read_to_end(&mut source)?;
        let end = RESOLUTION as usize;
        source[end - 4..end].copy_from_slice(&SECOND_IFD.to_le_bytes());
        output.start_file(
            path,
            SimpleFileOptions::default().compression_method(file.compression()),
        )?;
        output.write_all(&source)?;
    }
    Ok(output.finish()?.into_inner())
}

fn round_trip(format: FileFormat) -> Result<()> {
    let old_samples = [11, 22, 33, 44, 55, 66];
    let new_samples = [71, 72, 73, 74, 75, 76];
    let original = two_pages(old_samples);
    let replacement = two_pages(new_samples);
    assert_eq!(
        &original[..SECOND_STRIP as usize],
        &replacement[..SECOND_STRIP as usize]
    );
    let mut session = Session::default();
    let key = session.create(format)?;
    let doc = session.document(key)?;
    let start = doc.snapshot()?;
    let position = start.model().order().len();
    let picture = Picture {
        data: picture_data(original.as_slice().into())?,
        crop: Crop::default(),
        alt_text: ALT.into(),
    };
    let added = doc.edit(start.version(), |tx| {
        tx.insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 700_000,
            height_emu: 350_000,
            shape: Shape::Picture(picture),
        }))?;
        Ok(())
    })?;
    let (inserted, paths) = reopen(&mut session, format, &added)?;
    assert_eq!(paths.len(), 1);
    check_directories(image(&inserted, position)?, &original, old_samples)?;
    let saved = session.encode(&inserted, SaveTarget::NewFile)?;
    let broken = cyclic_second_directory(&saved, &paths[0])?;
    assert_eq!(
        session.open_bytes(&broken),
        Err(FileError::Image(ImageError::InvalidData))
    );
    assert_eq!(
        session.part(inserted.version().document, &paths[0])?,
        original
    );

    let doc = session.document(inserted.version().document)?;
    let id = inserted.model().order()[position];
    let crop = Crop::new(5_100, 9_020, 13_845, 22_000)?;
    let selected = doc.edit(inserted.version(), |tx| {
        tx.duplicate(id)?;
        tx.crop_picture(id, crop)
    })?;
    let (cropped, shared) = reopen(&mut session, format, &selected)?;
    assert_eq!(shared, [paths[0].clone(), paths[0].clone()]);
    assert_eq!(image(&cropped, position)?.crop, crop);
    assert_eq!(image(&cropped, position + 1)?.crop, Crop::default());
    check_directories(image(&cropped, position)?, &original, old_samples)?;

    let doc = session.document(cropped.version().document)?;
    let id = cropped.model().order()[position];
    let data = picture_data(replacement.as_slice().into())?;
    let changed = doc.edit(cropped.version(), |tx| tx.replace_picture(id, data))?;
    let (replaced, targets) = reopen(&mut session, format, &changed)?;
    assert_eq!(targets.len(), 2);
    assert_ne!(targets[0], paths[0]);
    assert_eq!(targets[1], paths[0]);
    assert_eq!(image(&replaced, position)?.crop, crop);
    assert_eq!(image(&replaced, position + 1)?.crop, Crop::default());
    check_directories(image(&replaced, position)?, &replacement, new_samples)?;
    check_directories(image(&replaced, position + 1)?, &original, old_samples)?;
    Ok(())
}

#[test]
fn ooxml_keeps_both_tiff_directories_when_only_the_second_page_changes() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        round_trip(FileFormat::Docx(class))?;
        round_trip(FileFormat::Pptx(class))?;
    }
    Ok(())
}

#[test]
fn odf_keeps_both_tiff_directories_when_only_the_second_page_changes() -> Result<()> {
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        round_trip(FileFormat::Odt(version))?;
        round_trip(FileFormat::Odp(version))?;
    }
    Ok(())
}
