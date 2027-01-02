use std::io::Write;
use std::sync::Arc;

use eoc_model::{Alignment, CustomShow, Drawing, Fill, Object, PlaceholderKind, Shape, SlideSize};

use super::*;

mod show;

fn word(bytes: &mut [u8], pos: usize, value: u16) {
    bytes[pos..pos + 2].copy_from_slice(&value.to_le_bytes());
}

fn dword(bytes: &mut [u8], pos: usize, value: u32) {
    bytes[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn wide(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn rec(kind: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(flags.to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    bytes.extend(data);
    bytes
}

fn container(kind: u16, children: &[Vec<u8>]) -> Vec<u8> {
    rec(kind, 15, &children.concat())
}

fn persist(key: u32, id: u32, texts: u32) -> Vec<u8> {
    rec(0x3f3, 0, &numbers(&[key, 4, texts, id, 0]))
}

fn atom(id: u32, preset: u16, flags: u32) -> Vec<u8> {
    rec(0xf00a, (preset << 4) | 2, &numbers(&[id, flags]))
}

fn properties(pairs: &[(u16, u32)], tail: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    for &(key, value) in pairs {
        data.extend(key.to_le_bytes());
        data.extend(value.to_le_bytes());
    }
    data.extend(tail);
    rec(0xf00b, 3 | ((pairs.len() as u16) << 4), &data)
}

fn anchor(top: i16, left: i16, right: i16, bottom: i16) -> Vec<u8> {
    let bytes: Vec<_> = [top, left, right, bottom]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    rec(0xf010, 0, &bytes)
}

fn page(number: u32, master: bool, objects: &[Vec<u8>], hidden: bool) -> Vec<u8> {
    let mut header = vec![0; 24];
    if !master {
        dword(&mut header, 12, 0x8000_0001);
        word(&mut header, 20, 2);
    }
    let mut show = [0; 16];
    show[10] = if hidden { 5 } else { 1 };
    let mut colors = [0; 32];
    colors[4..7].copy_from_slice(&[0x11, 0x22, 0x33]);
    let root = container(
        0xf004,
        &[
            rec(0xf009, 1, &numbers(&[0, 0, 5760, 4320])),
            atom(number * 1024, 0, 5),
        ],
    );
    let mut group = root;
    group.extend(objects.concat());
    let data = rec(
        0xf008,
        (number as u16) << 4,
        &numbers(&[
            1 + objects.len() as u32,
            number * 1024 + objects.len() as u32,
        ]),
    );
    let drawing = container(0xf002, &[data, rec(0xf003, 15, &group)]);
    container(
        if master { 0x3f8 } else { 0x3ee },
        &[
            rec(0x3ef, 2, &header),
            rec(0x3f9, 0, &show),
            container(0x40c, &[drawing]),
            rec(0x7f0, 16, &colors),
        ],
    )
}

fn slide(number: u32, data: &[u8]) -> Vec<u8> {
    let textbox = container(
        0xf00d,
        &[rec(0xf9f, 0, &numbers(&[4])), rec(0xfa8, 0, data)],
    );
    let shape = container(
        0xf004,
        &[
            atom(number * 1024 + 1, 0xca, 0xa00),
            anchor(0, 0, 576, 432),
            textbox,
        ],
    );
    page(number, false, &[shape], false)
}

fn group() -> Vec<u8> {
    let head = container(
        0xf004,
        &[
            rec(0xf009, 1, &numbers(&[0, 0, 576, 288])),
            atom(3075, 0, 0x201),
            anchor(288, 0, 1152, 864),
        ],
    );
    let rect = container(
        0xf004,
        &[
            atom(3076, 1, 0xa02),
            properties(&[(0x7f, 0x0040_0040)], &[]),
            rec(0xf00f, 0, &numbers(&[144, 0, 288, 288])),
        ],
    );
    let line = container(
        0xf004,
        &[
            atom(3077, 0x14, 0xa02),
            rec(0xf00f, 0, &numbers(&[0, 72, 576, 72])),
        ],
    );
    container(0xf003, &[head, rect, line])
}

fn picture(id: u32) -> Vec<u8> {
    container(
        0xf004,
        &[
            atom(id, 0x4b, 0xa00),
            properties(&[(0x102, 0x4000), (0x4104, 1), (0x8381, 4)], &wide("A\0")),
            anchor(576, 0, 1152, 1152),
        ],
    )
}

fn updated() -> Vec<u8> {
    let text = container(
        0xf004,
        &[
            atom(3073, 0xca, 0x820),
            properties(&[(0x81, 1000), (0x301, 1025)], &[]),
            container(0xf011, &[rec(0xbc3, 0, &numbers(&[0, 13]))]),
            container(0xf00d, &[rec(0xf9e, 0, &numbers(&[0]))]),
        ],
    );
    let ellipse = container(
        0xf004,
        &[
            atom(3074, 3, 0xa40),
            properties(
                &[
                    (4, 90 << 16),
                    (0x181, 0x0033_2211),
                    (0x182, 0x8000),
                    (0x1cb, 12700),
                    (0x8380, 4),
                    (0x3bf, 0x20002),
                ],
                &wide("B\0"),
            ),
            rec(0xf010, 0, &numbers(&[576, 1152, 2304, 1728])),
        ],
    );
    page(
        3,
        false,
        &[text, ellipse, group(), picture(3078), picture(3079)],
        true,
    )
}

fn bitmap() -> Vec<u8> {
    let mut dib = [0; 44];
    dword(&mut dib, 0, 40);
    dword(&mut dib, 4, 1);
    dword(&mut dib, 8, 1);
    word(&mut dib, 12, 1);
    word(&mut dib, 14, 24);
    dword(&mut dib, 20, 4);
    dib[40..43].copy_from_slice(&[3, 2, 1]);
    let mut data = vec![0; 16];
    data.push(255);
    data.extend(dib);
    rec(0xf01f, 0x7a80, &data)
}

fn runs() -> Vec<u8> {
    let mut data = numbers(&[4]);
    data.extend(0u16.to_le_bytes());
    data.extend(0x800u32.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(2u32.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data.extend(numbers(&[3, 0x70003]));
    for n in [1u16, 0, 22] {
        data.extend(n.to_le_bytes());
    }
    data.extend(numbers(&[0x0100_0000, 3, 2]));
    data.extend(2u16.to_le_bytes());
    data
}

fn document(latest: bool) -> Vec<u8> {
    let mut header = [0; 40];
    dword(&mut header, 0, 5760);
    dword(&mut header, 4, 4320);
    dword(&mut header, 8, 4320);
    dword(&mut header, 12, 5760);
    dword(&mut header, 16, 1);
    dword(&mut header, 20, 1);
    word(&mut header, 32, 1);
    let mut font = [0; 68];
    let family = wide("EOC-Latn");
    font[..family.len()].copy_from_slice(&family);
    let fonts = container(0x7d5, &[rec(0xfb7, 0, &font)]);
    let mut bse = [0; 36];
    bse[..2].copy_from_slice(&[7, 7]);
    dword(&mut bse, 20, bitmap().len() as u32);
    dword(&mut bse, 24, 2);
    let store = rec(0xf001, 0x1f, &rec(0xf007, 0x72, &bse));
    let dgg = container(
        0xf000,
        &[rec(0xf006, 0, &numbers(&[3080, 1, 12, 3])), store],
    );
    let slides = if latest {
        container(
            0xff0,
            &[
                persist(4, 257, 1),
                rec(0xf9f, 0, &numbers(&[0])),
                rec(0xfa0, 0, &wide("A\u{1f601}\r\u{521d}")),
                rec(0xfa1, 0, &runs()),
                persist(3, 256, 0),
            ],
        )
    } else {
        container(
            0xff0,
            &[persist(3, 256, 0), persist(4, 257, 0), persist(5, 258, 0)],
        )
    };
    let show = container(
        0x411,
        &[
            rec(0xfba, 0, &wide("ABC")),
            rec(0x412, 0, &numbers(&[256, 257, 256])),
        ],
    );
    container(
        0x3e8,
        &[
            rec(0x3e9, 1, &header),
            container(0x3f2, &[fonts]),
            container(0x40b, &[dgg]),
            rec(0xff0, 0x1f, &persist(2, 0x8000_0001, 0)),
            slides,
            container(0x410, &[show]),
            rec(0x3ea, 0, &[]),
        ],
    )
}

// Two independent saves. The second directory replaces the document and just one slide.
struct Sample {
    document: Vec<u8>,
    pictures: Vec<u8>,
    current: Vec<u8>,
    first: usize,
    last: usize,
    directory: usize,
    changed: usize,
}

fn edit(bytes: &mut Vec<u8>, previous: usize, entries: &[u32]) -> usize {
    let address = bytes.len();
    bytes.extend(rec(0x1772, 0, &numbers(entries)));
    let offset = bytes.len();
    bytes.extend(rec(
        0xff5,
        0,
        &numbers(&[256, 0x0300_0000, previous as u32, address as u32, 1, 6, 0]),
    ));
    offset
}

impl Sample {
    fn new() -> Self {
        let master = page(
            1,
            true,
            &[container(
                0xf004,
                &[atom(1025, 0xca, 0xa00), anchor(-1, 200, 776, 575)],
            )],
            false,
        );
        let mut bytes = Vec::new();
        let mut entries = vec![0x0050_0001];
        for item in [
            document(false),
            master,
            slide(2, b"B\xe9"),
            slide(3, b"C"),
            slide(4, b"D"),
        ] {
            entries.push(bytes.len() as u32);
            bytes.extend(item);
        }
        let first = edit(&mut bytes, 0, &entries);
        let new_doc = bytes.len() as u32;
        bytes.extend(document(true));
        let changed = bytes.len();
        bytes.extend(updated());
        let directory = bytes.len();
        let last = edit(
            &mut bytes,
            first,
            &[0x0010_0001, new_doc, 0x0010_0004, changed as u32],
        );
        let mut user = numbers(&[20, 0xe391_c05f, last as u32, 0x03f4_0001, 3]);
        user.push(b'A');
        user.extend(8u32.to_le_bytes());
        let mut current = rec(0xff6, 0, &user);
        current.extend(wide("A"));
        Self {
            document: bytes,
            pictures: bitmap(),
            current,
            first,
            last,
            directory,
            changed,
        }
    }

    fn pack(&self) -> Result<Vec<u8>> {
        let mut file = CompoundFile::create(Cursor::new(Vec::new()))?;
        file.create_stream("Current User")?
            .write_all(&self.current)?;
        file.create_stream("PowerPoint Document")?
            .write_all(&self.document)?;
        file.create_stream("Pictures")?.write_all(&self.pictures)?;
        file.create_stream("A")?.write_all(b"ABC")?;
        file.flush()?;
        Ok(file.into_inner().into_inner())
    }
}

fn drawing(model: &Model, i: usize) -> &Drawing {
    let Object::Drawing(shape) = model.object(model.order()[i]).unwrap() else {
        panic!()
    };
    shape
}

/// PowerPoint 16.0.20625 writes no stream shorter than 4096 bytes and fills them with zeros.
#[test]
fn a_user_stream_filled_with_zeros_is_read_and_one_filled_with_anything_else_is_not() -> Result<()>
{
    let named = Sample::new().current;
    let plain = named[..named.len() - 2].to_vec();
    for current in [named, plain] {
        let mut sample = Sample::new();
        sample.current = current;
        sample.current.resize(4096, 0);
        sample.pictures.resize(sample.pictures.len().max(4096), 0);
        let (model, _, total) = read(&sample.pack()?, 0..usize::MAX)?;
        assert_eq!((total, model.order().len()), (2, 8));
        sample.current[4095] = 1;
        rejected(&sample)?;
        sample.current[4095] = 0;
        sample.current.push(0);
        assert_eq!(probe(&sample.pack()?).err(), Some(Error::Limit));
        sample.current.pop();
        dword(&mut sample.current, 12, 0xf3d1_c4df);
        assert_eq!(probe(&sample.pack()?), Err(Error::CredentialRequired));
    }
    Ok(())
}

#[test]
fn current_edit_resolves_only_live_slides_and_binds_batched_custom_shows() -> Result<()> {
    let mut sample = Sample::new();
    let bytes = sample.pack()?;
    probe(&bytes)?;
    let (model, losses, total) = read(&bytes, 0..usize::MAX)?;
    assert_eq!(total, 2);
    assert_eq!(
        model.slide_size(),
        Some(SlideSize {
            width_emu: 9_144_000,
            height_emu: 6_858_000
        })
    );
    assert_eq!(model.slides().len(), 2);
    assert!(model.slide_hidden(model.slides()[0])?);
    assert!(!model.slide_hidden(model.slides()[1])?);
    assert_eq!(model.order().len(), 8);
    assert_eq!(model.slide_of(model.order()[0])?, Some(model.slides()[0]));
    assert_eq!(model.slide_of(model.order()[7])?, Some(model.slides()[1]));
    assert_eq!(drawing(&model, 7).shape, Shape::TextBox("B\u{e9}".into()));
    assert_eq!(
        drawing(&model, 0).shape,
        Shape::TextBox("A\u{1f601}\n\u{521d}".into())
    );
    assert!(
        losses
            .iter()
            .any(|d| d.subject == ConversionSubject::Part("A".into()))
    );
    assert!(losses.iter().any(
        |d| matches!(&d.subject, ConversionSubject::Markup {part, name, ..}
        if part == DOCUMENT && name == "0x03EE")
            && d.effect == ConversionEffect::Discard
    ));
    let (one, first_losses, count) = read(&bytes, 0..1)?;
    let (two, next_losses, count2) = read(&bytes, 1..2)?;
    assert_eq!((count, count2), (2, 2));
    assert_eq!((one.order().len(), two.order().len()), (7, 1));
    assert_eq!(drawing(&one, 0), drawing(&model, 0));
    assert_eq!(drawing(&two, 0), drawing(&model, 7));
    assert_eq!(losses, first_losses);
    assert!(next_losses.is_empty());
    let pages = [one.slides()[0], two.slides()[0]];
    assert_eq!(
        navigation(&bytes, &[&one, &two])?.shows,
        vec![CustomShow {
            name: "ABC".into(),
            slides: vec![pages[1], pages[0], pages[1]]
        }]
    );
    assert_eq!(navigation(&bytes, &[&one]).err(), Some(Error::InvalidRange));
    dword(&mut sample.current, 16, sample.first as u32);
    let (old, _, old_count) = read(&sample.pack()?, 0..3)?;
    assert_eq!(old_count, 3);
    assert_eq!(drawing(&old, 1).shape, Shape::TextBox("C".into()));
    assert_eq!(drawing(&old, 2).shape, Shape::TextBox("D".into()));
    Ok(())
}

#[test]
fn master_anchors_and_utf16_styles_apply_to_the_right_utf8_runs() -> Result<()> {
    let (model, _, _) = read(&Sample::new().pack()?, 0..1)?;
    let object = drawing(&model, 0);
    assert_eq!((object.left_emu, object.top_emu), (317_500, -1588));
    assert_eq!((object.width_emu, object.height_emu), (914_400, 914_401));
    let id = model.order()[0];
    let formats = model.text_formats(id)?;
    assert_eq!(formats.len(), 2);
    assert_eq!(formats[0].bytes, 0..5);
    assert_eq!(formats[1].bytes, 5..9);
    let f = &formats[0].format;
    assert_eq!((f.bold, f.italic), (Some(true), Some(false)));
    assert_eq!(f.font_family.as_deref(), Some("EOC-Latn"));
    assert_eq!(f.color_rgb, Some([17, 34, 51]));
    assert_eq!(f.font_size_hundredths_pt.unwrap().get(), 2200);
    assert_eq!(formats[1].format.italic, Some(true));
    let design = model.box_design(id)?.unwrap();
    assert_eq!(design.placeholder.unwrap().kind, PlaceholderKind::Title);
    assert_eq!(design.properties.margins[3], Some(1000));
    assert_eq!(design.paragraphs[&0].alignment, Some(Alignment::Center));
    assert_eq!(design.paragraphs[&1].level, Some(1));
    Ok(())
}

/// Font names of a collection, and the East Asian fonts of "Ab 中文あ" with runs of (letters, font, East Asian
/// font) and languages of (letters, language).
fn east_asian(
    runs: &[(u32, u16, Option<u16>)],
    languages: &[(u32, u16)],
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let faces = [("Georgia", 0), ("SimHei", 134), ("MS Gothic", 128)];
    let entries = faces.map(|(name, charset)| {
        let mut font = [0; 68];
        let name = wide(name);
        font[..name.len()].copy_from_slice(&name);
        font[64] = charset;
        rec(0xfb7, 0, &font)
    });
    let environment = container(0x3f2, &[container(0x7d5, &entries)]);
    let mut work = Work::new(true);
    let fonts = super::text::fonts(Some(records::Record::at(&environment, 0)?), &mut work)?;
    let mut style = numbers(&[7]);
    style.extend([0; 6]);
    for &(letters, font, named) in runs {
        let mask = 0x0001_0000 | named.map_or(0, |_| 0x0020_0000);
        style.extend(numbers(&[letters, mask]));
        for index in [Some(font), named].into_iter().flatten() {
            style.extend(index.to_le_bytes());
        }
    }
    let mut special = Vec::new();
    for &(letters, language) in languages {
        special.extend(numbers(&[letters, 7]));
        for value in [0, language, 0x0409] {
            special.extend(value.to_le_bytes());
        }
    }
    let body = container(
        0xf00d,
        &[
            rec(0xf9f, 0, &numbers(&[4])),
            rec(0xfa0, 0, &wide("Ab 中文あ")),
            rec(0xfa1, 0, &style),
            rec(0xfaa, 0, &special),
        ],
    );
    let record = records::Record::at(&body, 0)?;
    let text = super::text::textbox(record, &mut [], &fonts, None, &mut work)?;
    let named = text.design.theme_runs.into_iter().map(|run| {
        let Some(eoc_model::BoxFont::Named(family)) = run.east_asian else {
            panic!("{run:?}")
        };
        (run.bytes, family)
    });
    Ok(named.collect())
}

/// As PowerPoint 16.0.20625 reads such files: the font named for East Asian letters, else the one for all
/// letters where it belongs to the language, else the usual one of the language.
#[test]
fn east_asian_letters_of_an_old_run_take_the_font_of_their_language() -> Result<()> {
    let (english, chinese, japanese) = (0x0409, 0x0804, 0x0411);
    let mixed = [(3, english), (2, chinese), (2, japanese)];
    let all = |language| [(7, language)];
    let whole = |name: &str| vec![(0..12, name.to_owned())];
    // Equal neighbours are one run, or the file of today reads back otherwise.
    let named = [(3, 0, Some(1)), (4, 2, Some(1))];
    assert_eq!(east_asian(&named, &mixed)?, whole("SimHei"));
    let parts = |chinese: &str, japanese: &str| {
        vec![(3..9, chinese.to_owned()), (9..12, japanese.to_owned())]
    };
    for (font, expected) in [
        (0, parts("SimSun", "MS PGothic")),
        (1, parts("SimHei", "MS PGothic")),
        (2, parts("SimSun", "MS Gothic")),
    ] {
        assert_eq!(east_asian(&[(7, font, None)], &mixed)?, expected);
    }
    for (language, expected) in [
        (0x0404, "PMingLiU"),
        (0x0c04, "PMingLiU"),
        (0x0412, "Gulim"),
        (chinese, "SimHei"),
    ] {
        assert_eq!(
            east_asian(&[(7, 1, None)], &all(language))?,
            whole(expected)
        );
    }
    for language in [0, english] {
        assert_eq!(east_asian(&[(7, 1, None)], &all(language))?, []);
    }
    assert_eq!(east_asian(&[(7, 1, None)], &[])?, []);
    Ok(())
}

#[test]
fn officeart_groups_geometry_delayed_blips_and_preview_crop_are_editable() -> Result<()> {
    let data: Arc<[u8]> = Sample::new().pack()?.into();
    let (model, _, _) = read(&data, 0..1)?;
    let ids = model.order();
    let ellipse = drawing(&model, 1);
    assert_eq!(ellipse.shape, Shape::Ellipse);
    assert_eq!((ellipse.left_emu, ellipse.top_emu), (1_828_800, 914_400));
    let style = model.drawing_style(ids[1])?.unwrap();
    assert_eq!(style.angle, 5_400_000);
    assert!(style.flip_x);
    assert_eq!(style.fill, Some(Fill::Solid([17, 34, 51, 128])));
    assert_eq!(style.stroke.unwrap().width_emu, 12700);
    assert!(model.slide_object_settings(ids[1])?.hidden);
    assert_eq!(model.slide_object_settings(ids[1])?.name, "B");
    assert_eq!(drawing(&model, 2).shape, Shape::Rectangle);
    assert!(model.slide_object_settings(ids[2])?.lock_position);
    assert!(matches!(drawing(&model, 3).shape, Shape::Path(_)));
    assert_eq!(drawing(&model, 4).shape, Shape::Group(ids[2..4].to_vec()));
    assert_eq!(
        model
            .slide_object_settings(ids[4])?
            .child_space
            .unwrap()
            .width_emu,
        914_400
    );
    let Shape::Picture(picture) = &drawing(&model, 5).shape else {
        panic!()
    };
    assert_eq!(drawing(&model, 6).shape, drawing(&model, 5).shape);
    assert_eq!(picture.crop.left(), 25_000);
    assert_eq!(picture.alt_text, "A");
    assert_eq!((picture.data.width_px(), picture.data.height_px()), (1, 1));
    assert_eq!(picture.data.bytes()[14..], bitmap()[25..]);
    assert!(std::ptr::eq(
        picture.data.bytes().as_ptr(),
        match &drawing(&model, 6).shape {
            Shape::Picture(p) => p.data.bytes().as_ptr(),
            _ => panic!(),
        }
    ));
    Ok(())
}

fn rejected(sample: &Sample) -> Result<()> {
    let bytes = sample.pack()?;
    assert_eq!(read(&bytes, 0..2).err(), Some(Error::InvalidPackage));
    Ok(())
}

#[test]
fn invalid_edit_graph_overlap_encryption_and_picture_lengths_do_not_publish() -> Result<()> {
    let mut sample = Sample::new();
    dword(&mut sample.current, 12, 0xf3d1_c4df);
    assert_eq!(probe(&sample.pack()?), Err(Error::CredentialRequired));
    let mut sample = Sample::new();
    sample.document.extend(5u32.to_le_bytes());
    dword(&mut sample.document, sample.last + 4, 32);
    assert_eq!(
        read(&sample.pack()?, 0..1).err(),
        Some(Error::CredentialRequired)
    );
    let mut sample = Sample::new();
    dword(&mut sample.document, sample.last + 16, sample.last as u32);
    rejected(&sample)?;
    let mut sample = Sample::new();
    dword(&mut sample.document, sample.directory + 16, 0x0010_0001);
    rejected(&sample)?;
    let mut sample = Sample::new();
    dword(
        &mut sample.document,
        sample.directory + 20,
        sample.first as u32 - 1,
    );
    rejected(&sample)?;
    let mut sample = Sample::new();
    dword(&mut sample.document, sample.changed + 4, u32::MAX);
    rejected(&sample)?;
    let mut sample = Sample::new();
    sample.pictures.pop();
    rejected(&sample)?;
    let mut sample = Sample::new();
    let needle = rec(0xf9e, 0, &numbers(&[0]));
    let at = sample
        .document
        .windows(needle.len())
        .position(|b| b == needle)
        .unwrap();
    dword(&mut sample.document, at + 8, 1);
    rejected(&sample)?;
    Ok(())
}

#[test]
fn malformed_text_and_decompression_are_bounded_by_actual_declared_sizes() -> Result<()> {
    let mut sample = Sample::new();
    let source = wide("A\u{1f601}\r\u{521d}");
    let at = sample
        .document
        .windows(source.len())
        .position(|b| b == source)
        .unwrap();
    word(&mut sample.document, at + 4, 0x41);
    rejected(&sample)?;
    let mut sample = Sample::new();
    let source = runs();
    let at = sample
        .document
        .windows(source.len())
        .position(|b| b == source)
        .unwrap();
    dword(&mut sample.document, at + 22, 2);
    rejected(&sample)?;
    let mut header = [0; 50];
    header[49] = 0xfe;
    dword(&mut header, 16, u32::MAX);
    let image = rec(0xf01a, 0x3d40, &header);
    assert_eq!(
        images::embedded(&image, &mut Work::new(true)).err(),
        Some(Error::Limit)
    );
    let mut writer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    writer.write_all(&[0; 5000])?;
    let compressed = writer.finish()?;
    dword(&mut header, 16, 20);
    dword(&mut header, 44, compressed.len() as u32);
    let image = rec(0xf01a, 0x3d40, &[header.to_vec(), compressed].concat());
    assert_eq!(
        images::embedded(&image, &mut Work::new(true)).err(),
        Some(Error::InvalidPackage)
    );
    Ok(())
}

#[test]
fn live_binary_deck_converts_to_editable_native_pages_with_media_and_navigation() -> Result<()> {
    use crate::{Conformance, FileFormat, ImportFormat, Input, OdfVersion, Package};
    use eoc_model::{Location, Segment};
    let bytes = Sample::new().pack()?;
    let (mut package, document) = Package::open_first_bytes(&bytes, 1)
        .inspect_err(|code| eprintln!("stage=binary_deck_open code={code:?}"))?;
    assert_eq!(package.input(), Input::Import(ImportFormat::Ppt));
    let first = document.snapshot()?;
    let title = first.model().order()[0];
    let batch = package
        .prepare_load(1)
        .inspect_err(|code| eprintln!("stage=binary_deck_prepare code={code:?}"))?
        .unwrap();
    package
        .publish_load(&document, batch)
        .inspect_err(|code| eprintln!("stage=binary_deck_publish code={code:?}"))?;
    let loaded = document.snapshot()?;
    let last = loaded.model().slides()[1];
    assert_eq!(
        loaded.model().custom_shows()[0].slides,
        [last, loaded.model().slides()[0], last]
    );
    let source = document.edit(loaded.version(), |tx| {
        let blank = tx.insert_slide(1)?;
        tx.set_slide_link(loaded.model().order()[3], Some(blank))?;
        tx.set_slide_link(title, Some(last))
    })?;
    for target in [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ] {
        let trace = |stage: &'static str| {
            move |code: &Error| {
                eprintln!("stage=binary_deck_{stage} target={target:?} code={code:?}")
            }
        };
        let plan = package
            .plan_conversion(&source, target)
            .inspect_err(trace("plan"))?;
        assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        assert!(plan.differences().iter().any(|d| d.subject
            == ConversionSubject::Diagnostic(Location::Object(title))
            && d.effect == ConversionEffect::Flatten));
        let encoded = plan.encode_confirmed().inspect_err(trace("encode"))?;
        let (saved, current) = Package::open(&encoded).inspect_err(trace("reopen"))?;
        assert_eq!(saved.input(), Input::Document(target));
        let view = current.snapshot()?;
        let model = view.model();
        let pages = model.slides();
        assert_eq!(pages.len(), 3);
        assert_eq!(model.slide_size(), source.model().slide_size());
        assert!(model.slide_hidden(pages[0])?);
        assert!(!model.slide_hidden(pages[1])?);
        assert!(!model.slide_hidden(pages[2])?);
        assert_eq!(
            model.custom_shows(),
            [CustomShow {
                name: "ABC".into(),
                slides: vec![pages[2], pages[0], pages[2]]
            }]
        );
        let frames = model.page_objects()?;
        assert!(frames[&pages[1]].is_empty());
        assert_eq!(frames[&pages[2]].len(), 1);
        let ids = crate::slides::ordered_objects(
            model,
            crate::slides::order::roots(model, &frames[&pages[0]])?,
        )?;
        assert_eq!(ids.len(), 7);
        assert_eq!(model.slide_link(ids[0])?, Some(pages[2]));
        assert_eq!(model.slide_link(ids[3])?, Some(pages[1]));
        assert_eq!(model.slide_link(ids[4])?, None);
        assert_eq!(model.object(ids[0])?, source.model().object(title)?);
        assert_eq!(
            model.object(frames[&pages[2]][0])?,
            source.model().object(loaded.model().order()[7])?
        );
        let design = model.box_design(ids[0])?.unwrap();
        assert_eq!(design.placeholder.unwrap().kind, PlaceholderKind::Title);
        assert_eq!(design.properties.margins[3], Some(1000));
        assert_eq!(design.paragraphs[&0].alignment, Some(Alignment::Center));
        let runs = model.text_formats(ids[0])?;
        assert_eq!(runs[0].format.font_family.as_deref(), Some("EOC-Latn"));
        assert_eq!(runs[0].bytes, 0..5);
        assert_eq!(runs.last().unwrap().format.italic, Some(true));
        let paint = model.drawing_style(ids[1])?.unwrap();
        assert_eq!(paint.fill, Some(Fill::Solid([17, 34, 51, 128])));
        assert!(paint.flip_x);
        assert_eq!(paint.angle, 5_400_000);
        assert!(model.slide_object_settings(ids[1])?.hidden);
        assert!(model.slide_object_settings(ids[2])?.lock_position);
        let Object::Drawing(group) = model.object(ids[4])? else {
            panic!()
        };
        assert_eq!(group.shape, Shape::Group(vec![ids[2], ids[3]]));
        let Object::Drawing(line) = model.object(ids[3])? else {
            panic!()
        };
        assert!(
            matches!(&line.shape,Shape::Path(p) if matches!(p.segments.as_slice(),[Segment::Move(_),Segment::Line(_)]))
        );
        for &id in &ids[5..7] {
            assert_eq!(
                model.object(id)?,
                source.model().object(loaded.model().order()[5])?
            );
        }
        let revised = current.edit(view.version(), |tx| tx.set_slide_hidden(pages[2], true))?;
        let changed = saved.encode(&revised).inspect_err(trace("edit"))?;
        let again = Package::open(&changed)
            .inspect_err(trace("edit_reopen"))?
            .1
            .snapshot()?;
        assert!(again.model().slide_hidden(again.model().slides()[2])?);
        assert_eq!(again.model().order().len(), 8);
    }
    assert_eq!(
        source
            .model()
            .box_design(title)?
            .unwrap()
            .placeholder
            .unwrap()
            .index,
        Some(0)
    );
    assert_eq!(source.model().text_formats(title)?[1].bytes, 5..9);
    assert_eq!(source.version(), document.snapshot()?.version());
    assert_eq!(
        package.imported.as_ref().unwrap().bytes.as_ref(),
        bytes.as_slice()
    );
    Ok(())
}
