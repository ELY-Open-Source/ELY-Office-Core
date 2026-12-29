use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::num::NonZeroU64;

use eoc::model::{Crop, Drawing, Object, Picture, Shape, Snapshot};
use eoc::render::{Draw, EMU_PER_LOGICAL_PX, RenderError, Viewport, picture_data};
use eoc::{Conformance, FileFormat, Input, Layout, SaveTarget, Session};
use eoc_io::Result;
use zip::ZipArchive;

const SLIDE: &str = "ppt/slides/slide1.xml";
const LINKS: &str = "ppt/slides/_rels/slide1.xml.rels";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";

// Same primitives as eoc-render's metafile tests. EMF bounds are inclusive.
fn emf() -> Vec<u8> {
    let records: &[&[u32]] = &[
        &[39, 1, 0, 0x0080ff, 0], // EMR_CREATEBRUSHINDIRECT
        &[37, 1],
        &[37, 0x8000_0008], // NULL_PEN
        &[43, 12, 22, 18, 30],
        &[37, 0x8000_0000], // WHITE_BRUSH
        &[40, 1],
        &[42, 18, 22, 26, 30],
        &[15, 25, 31, 0xff0000],
        &[14, 0, 16, 20],
    ];
    let mut words = vec![1, 88, 10, 20, 25, 31, 0, 0, 422, 317, 0x464d_4520, 0x10000];
    words.extend([
        0,
        1 + records.len() as u32,
        2,
        0,
        0,
        0,
        1920,
        1080,
        508,
        286,
    ]);
    for record in records {
        words.extend([record[0], 4 * (1 + record.len() as u32)]);
        words.extend_from_slice(&record[1..]);
    }
    words[12] = 4 * words.len() as u32;
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

// A placeable WMF at 192 units/inch with a nonzero window origin.
fn wmf() -> Vec<u8> {
    let records: &[&[u16]] = &[
        &[0x02fa, 5, 0, 0, 0, 0], // META_CREATEPENINDIRECT
        &[0x012d, 0],
        &[0x02fc, 0, 255, 0, 0],
        &[0x012d, 1],
        &[0x041b, 40, 26, 24, 14],
        &[0x02fc, 0, 0, 255, 0],
        &[0x012d, 2],
        &[0x0418, 40, 42, 24, 26],
        &[0],
    ];
    let mut words = vec![0xcdd7u16, 0x9ac6, 0, 10, 20, 42, 44, 192, 0, 0];
    words.push(words.iter().fold(0, |a, b| a ^ b));
    let start = words.len();
    words.extend([1, 9, 0x300, 0, 0, 3, 0, 0, 0]);
    for record in records {
        let size = 2 + record.len() as u16;
        words[start + 6] = words[start + 6].max(size);
        words.extend([size, 0]);
        words.extend_from_slice(record);
    }
    words[start + 3] = (words.len() - start) as u16;
    words.into_iter().flat_map(u16::to_le_bytes).collect()
}

fn picture(bytes: &[u8], x: i64, crop: Crop) -> Result<Object> {
    let data = picture_data(bytes.into())?;
    assert_eq!((data.width_px(), data.height_px()), (16, 12));
    Ok(Object::Drawing(Drawing {
        left_emu: x * EMU_PER_LOGICAL_PX,
        top_emu: 0,
        width_emu: 16 * EMU_PER_LOGICAL_PX as u64,
        height_emu: 12 * EMU_PER_LOGICAL_PX as u64,
        shape: Shape::Picture(Picture {
            data,
            crop,
            alt_text: x.to_string(),
        }),
    }))
}

fn check_package(
    bytes: &[u8],
    class: Conformance,
    media: &[Vec<u8>; 2],
    cropped: Option<usize>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut parts = BTreeMap::new();
    for index in 0..zip.len() {
        let mut file = zip.by_index(index)?;
        let mut body = Vec::new();
        file.read_to_end(&mut body)?;
        assert!(parts.insert(file.name()?.into_owned(), body).is_none());
    }
    let (drawing, rel, half) = match class {
        Conformance::Strict => (
            "http://purl.oclc.org/ooxml/drawingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "50.000%",
        ),
        Conformance::Transitional => (
            "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "50000",
        ),
    };
    let xml =
        |path: &str| roxmltree::Document::parse(str::from_utf8(&parts[path]).unwrap()).unwrap();
    let slide = xml(SLIDE);
    let links = xml(LINKS);
    let types = xml("[Content_Types].xml");
    let blips: Vec<_> = slide
        .descendants()
        .filter(|n| n.has_tag_name((drawing, "blip")))
        .collect();
    assert_eq!(blips.len(), 2);
    let image = format!("{rel}/image");
    let mut crop_range = None;
    for (i, blip) in blips.into_iter().enumerate() {
        let id = blip.attribute((rel, "embed")).unwrap();
        assert!(!blip.has_attribute((rel, "link")));
        let link = links
            .root_element()
            .children()
            .find(|n| n.has_tag_name((RELS, "Relationship")) && n.attribute("Id") == Some(id))
            .unwrap();
        assert_eq!(link.attribute("Type"), Some(image.as_str()));
        assert_eq!(
            link.attribute("TargetMode").unwrap_or("Internal"),
            "Internal"
        );
        let target = link.attribute("Target").unwrap();
        let path = target.strip_prefix('/').unwrap();
        assert!(path.starts_with("ppt/media/"));
        assert!(path.ends_with([".emf", ".wmf"][i]));
        assert_eq!(parts[path], media[i]);
        let mime = types
            .root_element()
            .children()
            .find(|n| {
                n.has_tag_name((TYPES, "Override")) && n.attribute("PartName") == Some(target)
            })
            .unwrap();
        assert_eq!(
            mime.attribute("ContentType"),
            Some(["image/emf", "image/wmf"][i])
        );
        let rect = blip
            .parent_element()
            .unwrap()
            .children()
            .find(|n| n.has_tag_name((drawing, "srcRect")));
        if cropped == Some(i) {
            let rect = rect.unwrap();
            assert_eq!(rect.attribute(["l", "r"][i]), Some(half));
            crop_range = Some(rect.range());
        } else {
            assert!(rect.is_none());
        }
    }
    // The source rectangle is the only allowed change across all ZIP entries.
    if let Some(range) = crop_range {
        parts.get_mut(SLIDE).unwrap().drain(range);
    }
    Ok(parts)
}

fn check_pixels(
    session: &Session<'_>,
    snapshot: &Snapshot,
    cropped: Option<usize>,
) -> std::result::Result<(), RenderError> {
    let unit = EMU_PER_LOGICAL_PX as u64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(32 * unit).unwrap(),
        content_height_emu: NonZeroU64::new(12 * unit).unwrap(),
    };
    let mut view = session.attach_view(snapshot.version().document, layout)?;
    let draws: Vec<_> = snapshot
        .model()
        .order()
        .iter()
        .map(|&id| Draw::Drawing {
            id,
            angle: 0,
            rgba: [255; 4],
        })
        .collect();
    let viewport = Viewport::new(32, 12, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &draws)?;
    assert!(frame.notices().is_empty());
    let tile = frame.paint(viewport.tile_area(0, 0).unwrap(), 32 * 12 * 4)?;
    session.check_frame(&view, tile.key())?;
    let pixel = |x: usize, y: usize| tile.pixels().as_chunks::<4>().0[y * 32 + x];
    let orange = [255, 128, 0, 255];
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    assert_eq!(pixel(0, 0), [0; 4]);
    assert_eq!(
        pixel(4, 6),
        if cropped == Some(0) { [255; 4] } else { orange }
    );
    assert_eq!(pixel(12, 6), [255; 4]);
    assert_eq!(pixel(15, 11), blue);
    assert_eq!(pixel(16, 0), [0; 4]);
    assert_eq!(pixel(22, 6), red);
    assert_eq!(pixel(28, 6), if cropped == Some(1) { red } else { blue });
    assert_eq!(pixel(31, 11), [0; 4]);
    Ok(())
}

#[test]
fn embedded_emf_and_placeable_wmf_keep_their_sources_and_render_each_crop() -> Result<()> {
    let media = [emf(), wmf()];
    for class in [Conformance::Strict, Conformance::Transitional] {
        let format = FileFormat::Pptx(class);
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let first = picture(&media[0], 0, Crop::default())?;
        let second = picture(&media[1], 16, Crop::default())?;
        let inserted = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(first)?;
            tx.insert(second)?;
            Ok(())
        })?;
        let bytes = session.encode(&inserted, SaveTarget::NewFile)?;
        let original = check_package(&bytes, class, &media, None)?;
        let opened = session.open_bytes(&bytes)?;
        assert_eq!(session.input(opened)?, Input::Document(format));
        let base = session.document(opened)?.snapshot()?;
        let ids = base.model().order();
        assert_eq!(ids.len(), 2);
        check_pixels(&session, &base, None).unwrap();
        let crops = [Crop::new(50_000, 0, 0, 0)?, Crop::new(0, 0, 50_000, 0)?];
        for (i, crop) in crops.into_iter().enumerate() {
            let doc = session.document(opened)?;
            let changed = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.crop_picture(ids[i], crop)
            })?;
            let saved = session.encode(&changed, SaveTarget::NewFile)?;
            assert_eq!(check_package(&saved, class, &media, Some(i))?, original);
            let restored = doc.undo(changed.version())?;
            assert_eq!(restored.content_id(), base.content_id());
            let reopened = session.open_bytes(&saved)?;
            assert_eq!(session.input(reopened)?, Input::Document(format));
            let state = session.document(reopened)?.snapshot()?;
            assert_eq!(state.model().order().len(), 2);
            for (j, &id) in state.model().order().iter().enumerate() {
                let inset = if j == i { crop } else { Crop::default() };
                let expected = picture(&media[j], j as i64 * 16, inset)?;
                assert_eq!(state.model().object(id)?, &expected);
            }
            check_pixels(&session, &state, Some(i)).unwrap();
        }
    }
    Ok(())
}
