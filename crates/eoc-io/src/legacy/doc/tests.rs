use std::io::Write;

use eoc_model::{Alignment, Break, LineSpacing, Object, Script, UnreadKind, UnreadPlace};

use super::binary::{uint, word};
use super::fib::{CHARACTERS, CLX, FIELDS, FONTS, PARAGRAPHS, SECTIONS, STYLES};
use super::*;

const TEXT: usize = 2048;
const CHPX: usize = 3072;
const PAPX: usize = 3584;

fn put16(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

fn append16(bytes: &mut Vec<u8>, value: usize) {
    bytes.extend(u16::try_from(value).unwrap().to_le_bytes());
}

fn append32(bytes: &mut Vec<u8>, value: usize) {
    bytes.extend(u32::try_from(value).unwrap().to_le_bytes());
}

fn lp(bytes: &mut Vec<u8>, data: &[u8]) {
    append16(bytes, data.len());
    bytes.extend(data);
    if !data.len().is_multiple_of(2) {
        bytes.push(0);
    }
}

struct Piece {
    start: usize,
    compressed: bool,
    data: Vec<u8>,
    prm: usize,
}

impl Piece {
    fn packed(start: usize, bytes: &[u8]) -> Self {
        Self {
            start,
            compressed: true,
            data: bytes.into(),
            prm: 0,
        }
    }

    fn unicode(start: usize, value: &str) -> Self {
        Self {
            start,
            compressed: false,
            data: value.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            prm: 0,
        }
    }

    fn len(&self) -> usize {
        if self.compressed {
            self.data.len()
        } else {
            self.data.len() / 2
        }
    }
}

// The FIB, formatting pages and piece table are built independently from the import code.
#[derive(Clone)]
struct Sample {
    word: Vec<u8>,
    table: Vec<u8>,
    table_name: &'static str,
}

fn stylesheet(records: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut header = vec![0; 18];
    put16(&mut header, 0, 15);
    put16(&mut header, 2, 10);
    put16(&mut header, 4, 1);
    put16(&mut header, 6, 108);
    put16(&mut header, 8, 15);
    let mut sheet = Vec::new();
    lp(&mut sheet, &header);
    for index in 0..15 {
        let std = records
            .iter()
            .find(|(id, _)| *id == index)
            .map_or(&[][..], |(_, bytes)| bytes.as_slice());
        lp(&mut sheet, std);
    }
    sheet
}

fn paragraph_style(index: usize, parent: usize, pap: &[u8], chp: &[u8]) -> Vec<u8> {
    let mut record = vec![0; 10];
    put16(&mut record, 0, index);
    put16(&mut record, 2, (parent << 4) | 1);
    put16(&mut record, 4, 2);
    append16(&mut record, 1);
    append16(&mut record, usize::from(b'A') + index);
    append16(&mut record, 0);
    let mut props = Vec::new();
    append16(&mut props, index);
    props.extend(pap);
    lp(&mut record, &props);
    lp(&mut record, chp);
    let size = record.len();
    put16(&mut record, 6, size);
    record
}

fn font_table(names: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    append16(&mut bytes, names.len());
    append16(&mut bytes, 0);
    for name in names {
        let mut font = vec![0; 39];
        put16(&mut font, 1, 400);
        font.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        append16(&mut font, 0);
        bytes.push(font.len().try_into().unwrap());
        bytes.extend(font);
    }
    bytes
}

impl Sample {
    fn simple(value: &[u8]) -> Self {
        Self::new(0xc1, false, &[Piece::packed(TEXT, value)], &[])
    }

    fn new(version: usize, table_one: bool, pieces: &[Piece], prcs: &[&[u8]]) -> Self {
        let (count, extra, dop) = match version {
            0x00c1 => (93, 0, 500),
            0x00d9 => (108, 2, 544),
            0x0101 => (136, 2, 594),
            0x010c => (164, 2, 616),
            0x0112 => (183, 5, 674),
            _ => panic!(),
        };
        let mut sample = Self {
            word: vec![0; 4096],
            table: vec![0; 4],
            table_name: if table_one { "1Table" } else { "0Table" },
        };
        let word = &mut sample.word;
        put16(word, 0, 0xa5ec);
        put16(word, 2, 0xc1);
        put16(word, 6, 0x0409);
        put16(word, 10, 0x10f0 | (usize::from(table_one) << 9));
        put16(word, 12, 0xbf);
        put16(word, 32, 14);
        put16(word, 62, 22);
        put32(word, 64, 4096);
        put16(word, 152, count);
        put16(word, 154 + count * 8, extra);
        if extra != 0 {
            put16(word, 156 + count * 8, version);
        }
        let first = pieces.iter().map(|p| p.start).min().unwrap();
        let last = pieces.iter().map(|p| p.start + p.data.len()).max().unwrap();
        assert!(last <= CHPX);
        let mut marks = Vec::new();
        let mut cp = 0;
        let mut plc = Vec::new();
        for piece in pieces {
            append32(&mut plc, cp);
            cp += piece.len();
            word[piece.start..piece.start + piece.data.len()].copy_from_slice(&piece.data);
            let stride = if piece.compressed { 1 } else { 2 };
            for (index, data) in piece.data.chunks_exact(stride).enumerate() {
                if matches!(data, [7 | 13] | [7 | 13, 0]) {
                    marks.push(piece.start + (index + 1) * stride);
                }
            }
        }
        append32(&mut plc, cp);
        put32(word, 76, cp);
        for piece in pieces {
            append16(&mut plc, 0);
            append32(
                &mut plc,
                if piece.compressed {
                    0x4000_0000 | (piece.start * 2)
                } else {
                    piece.start
                },
            );
            append16(&mut plc, piece.prm);
        }
        marks.push(last);
        marks.sort_unstable();
        marks.dedup();
        let mut clx = Vec::new();
        for prc in prcs {
            clx.push(1);
            append16(&mut clx, prc.len());
            clx.extend(*prc);
        }
        clx.push(2);
        append32(&mut clx, plc.len());
        clx.extend(plc);
        sample.set(STYLES, &stylesheet(&[]));
        sample.set(31, &vec![0; dop]);
        sample.set(CLX, &clx);
        sample.page(false, first, &[(last, &[])]);
        let runs = marks
            .into_iter()
            .map(|end| (end, &[][..]))
            .collect::<Vec<_>>();
        sample.page(true, first, &runs);
        sample
    }

    fn set(&mut self, index: usize, value: &[u8]) {
        let at = 154 + 8 * index;
        put32(&mut self.word, at, self.table.len());
        put32(&mut self.word, at + 4, value.len());
        self.table.extend(value);
    }

    fn start(&self, index: usize) -> usize {
        uint(&self.word, 154 + 8 * index).unwrap()
    }

    fn page(&mut self, paragraph: bool, first: usize, runs: &[(usize, &[u8])]) {
        let (start, stride, key) = if paragraph {
            (PAPX, 13, PARAGRAPHS)
        } else {
            (CHPX, 1, CHARACTERS)
        };
        let page = &mut self.word[start..start + 512];
        page.fill(0);
        put32(page, 0, first);
        page[511] = runs.len().try_into().unwrap();
        let mut tail = 510;
        let header = (runs.len() + 1) * 4;
        for (index, &(end, properties)) in runs.iter().enumerate() {
            put32(page, index * 4 + 4, end);
            if properties.is_empty() {
                continue;
            }
            let mut raw = Vec::new();
            if paragraph {
                if properties.len().is_multiple_of(2) {
                    raw.push(0);
                }
                raw.push(properties.len().div_ceil(2).try_into().unwrap());
            } else {
                raw.push(properties.len().try_into().unwrap());
            }
            raw.extend(properties);
            tail -= raw.len().next_multiple_of(2);
            assert!(tail >= header + stride * runs.len());
            page[header + index * stride] = (tail / 2).try_into().unwrap();
            page[tail..tail + raw.len()].copy_from_slice(&raw);
        }
        let mut directory = Vec::new();
        append32(&mut directory, first);
        append32(&mut directory, runs.last().unwrap().0);
        append32(&mut directory, start / 512);
        self.set(key, &directory);
    }

    fn pack(&self) -> Result<Vec<u8>> {
        self.with_extra(&[])
    }

    fn with_extra(&self, extra: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let mut file = CompoundFile::create(Cursor::new(Vec::new()))?;
        file.create_stream(WORD)?.write_all(&self.word)?;
        file.create_stream(self.table_name)?
            .write_all(&self.table)?;
        for &(path, data) in extra {
            if let Some((name, _)) = path.split_once('/') {
                file.create_storage(name)?;
            }
            file.create_stream(path)?.write_all(data)?;
        }
        file.flush()?;
        Ok(file.into_inner().into_inner())
    }
}

fn paragraphs(model: &Model) -> Vec<&str> {
    model
        .order()
        .iter()
        .map(|id| {
            let Object::Paragraph(text) = model.object(*id).unwrap() else {
                panic!()
            };
            text.as_str()
        })
        .collect()
}

fn invalid(sample: &Sample) -> Result<()> {
    assert_eq!(
        read(&sample.pack()?, 0..1).err(),
        Some(Error::InvalidPackage)
    );
    Ok(())
}

#[test]
fn all_fib_versions_resolve_the_selected_table_and_physical_piece_order() -> Result<()> {
    let mut first = Piece::packed(TEXT + 64, &[0x93, b'A', 0x94, 0x80]);
    first.prm = 0x01aa;
    let mut unicode = Piece::unicode(TEXT, "\u{4e2d}\u{301}\r");
    unicode.prm = 1;
    let last = Piece::packed(TEXT + 32, b"B\r\r");
    let pieces = [first, unicode, last];
    for version in [0xc1, 0xd9, 0x101, 0x10c, 0x112] {
        for one in [false, true] {
            let sample = Sample::new(version, one, &pieces, &[&[0x36, 0x08, 1]]);
            let unused = if one { "0Table" } else { "1Table" };
            let bytes = sample.with_extra(&[(unused, &[0xff; 8])])?;
            probe(&bytes)?;
            let (model, losses, count) = read(&bytes, 0..usize::MAX)?;
            assert_eq!(count, 3);
            assert_eq!(paragraphs(&model), ["“A”\u{80}中\u{301}", "B", ""]);
            let runs = model.text_formats(model.order()[0])?;
            assert_eq!(runs.len(), 2);
            assert_eq!(runs[0].bytes, 0.."“A”\u{80}".len());
            assert_eq!(runs[0].format.bold, Some(true));
            assert_eq!(runs[1].format.italic, Some(true));
            assert!(
                losses
                    .iter()
                    .any(|d| d.subject == ConversionSubject::Part(unused.into()))
            );
            let (first, report, total) = read(&bytes, 0..1)?;
            assert_eq!(total, count);
            assert_eq!(report, losses);
            assert_eq!(paragraphs(&first), ["“A”\u{80}中\u{301}"]);
            let (second, later, total) = read(&bytes, 1..3)?;
            assert_eq!(total, count);
            assert_eq!(paragraphs(&second), ["B", ""]);
            assert!(later.is_empty());
        }
    }
    Ok(())
}

#[test]
fn a_utf16_pair_may_cross_nonadjacent_piece_boundaries() -> Result<()> {
    let mut left = Piece::unicode(TEXT + 128, "1");
    left.data.extend(0xd83du16.to_le_bytes());
    let mut right = Piece::unicode(TEXT, "\r");
    right.data.splice(..0, 0xde00u16.to_le_bytes());
    let mut sample = Sample::new(0x112, true, &[left, right], &[]);
    let (model, _, _) = read(&sample.pack()?, 0..1)?;
    assert_eq!(paragraphs(&model), ["1😀"]);
    put16(&mut sample.word, TEXT, 0x00c1);
    invalid(&sample)?;
    put16(&mut sample.word, TEXT + 130, 0x00c1);
    put16(&mut sample.word, TEXT, 0xde00);
    invalid(&sample)
}

#[test]
fn inherited_style_and_direct_runs_use_utf8_offsets_and_relative_toggles() -> Result<()> {
    let mut sample = Sample::simple(b"AB\rC\r");
    let normal = paragraph_style(0, 0xfff, &[0x61, 0x24, 1], &[0x35, 8, 1, 0x43, 0x4a, 24, 0]);
    let heading = paragraph_style(1, 0, &[], &[0x36, 8, 1]);
    sample.set(STYLES, &stylesheet(&[(0, normal), (1, heading)]));
    sample.set(FONTS, &font_table(&["F1", "F2"]));
    sample.page(
        true,
        TEXT,
        &[(TEXT + 3, &[1, 0]), (TEXT + 5, &[0, 0, 0x61, 0x24, 2])],
    );
    sample.page(
        false,
        TEXT,
        &[
            (
                TEXT + 1,
                &[
                    0x35, 0x08, 0x81, 0x70, 0x68, 0x31, 0x76, 0xe4, 0, 0x48, 0x2a, 1, 0x0c, 0x2a, 7,
                ],
            ),
            (
                TEXT + 2,
                &[
                    0x4f, 0x4a, 1, 0, 0x35, 8, 0x80, 0x42, 0x2a, 6, 0x48, 0x2a, 2,
                ],
            ),
            (TEXT + 5, &[]),
        ],
    );
    let (model, losses, _) = read(&sample.pack()?, 0..2)?;
    let a = model.order()[0];
    let b = model.order()[1];
    let first = model.paragraph_format(a)?;
    assert_eq!(first.heading_level.unwrap().get(), 1);
    assert_eq!(first.alignment, Some(Alignment::Center));
    assert_eq!(model.paragraph_format(b)?.alignment, Some(Alignment::End));
    let runs = model.text_formats(a)?;
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].format.bold, Some(false));
    assert_eq!(runs[0].format.italic, Some(true));
    assert_eq!(runs[0].format.color_rgb, Some([0x31, 0x76, 0xe4]));
    assert_eq!(runs[0].format.highlight_rgb, Some([255, 255, 0]));
    assert_eq!(runs[0].format.script, Some(Script::Superscript));
    assert_eq!(runs[1].format.script, Some(Script::Subscript));
    assert_eq!(runs[0].format.font_family.as_deref(), Some("F1"));
    assert_eq!(runs[1].format.font_family.as_deref(), Some("F2"));
    assert_eq!(runs[1].format.bold, Some(true));
    assert_eq!(runs[1].format.color_rgb, Some([255, 0, 0]));
    assert_eq!(runs[1].format.font_size_hundredths_pt.unwrap().get(), 1200);
    assert!(
        losses.iter().any(
            |d| matches!(&d.subject, ConversionSubject::Markup { name, .. } if name == "Stshf")
        )
    );
    Ok(())
}

#[test]
fn style_cycles_missing_bases_and_invalid_font_indices_are_rejected() -> Result<()> {
    let mut sample = Sample::simple(b"A\r");
    let first = paragraph_style(0, 1, &[], &[]);
    let second = paragraph_style(1, 0, &[], &[]);
    sample.set(STYLES, &stylesheet(&[(0, first.clone()), (1, second)]));
    invalid(&sample)?;
    sample.set(STYLES, &stylesheet(&[(0, first)]));
    invalid(&sample)?;
    sample.set(STYLES, &stylesheet(&[]));
    sample.page(false, TEXT, &[(TEXT + 2, &[0x4f, 0x4a, 2, 0])]);
    invalid(&sample)
}

fn fields(input: &[u8]) -> Sample {
    let mut sample = Sample::simple(input);
    let mut table = Vec::new();
    let mut runs: Vec<(usize, &[u8])> = Vec::new();
    let mut start = TEXT;
    for (index, &c) in input.iter().enumerate() {
        if (0x13..=0x15).contains(&c) {
            append32(&mut table, index);
            if start < TEXT + index {
                runs.push((TEXT + index, &[]));
            }
            start = TEXT + index + 1;
            runs.push((start, &[0x55, 8, 1]));
        }
    }
    append32(&mut table, input.len());
    for &c in input {
        if (0x13..=0x15).contains(&c) {
            table.extend([c, if c == 0x13 { 1 } else { 0 }]);
        }
    }
    if start < TEXT + input.len() {
        runs.push((TEXT + input.len(), &[]));
    }
    sample.set(FIELDS, &table);
    sample.page(false, TEXT, &runs);
    sample
}

#[test]
fn nested_fields_show_results_without_running_instructions() -> Result<()> {
    let mut sample = fields(b"A\x13DDE\x13X\x14Y\x15\x14B\x13Z\x14C\x15D\x15\x13E\x15F\r");
    let bytes = sample.with_extra(&[("Macros/Module1", &[1, 2, 3]), ("Data", &[1])])?;
    let (model, losses, _) = read(&bytes, 0..1)?;
    assert_eq!(paragraphs(&model), ["ABCDF"]);
    assert!(
        losses
            .iter()
            .any(|d| d.subject == ConversionSubject::Part("Macros/Module1".into()))
    );
    assert!(
        losses
            .iter()
            .any(|d| d.subject == ConversionSubject::Part("Data".into()))
    );
    assert!(
        losses
            .iter()
            .any(|d| d.effect == ConversionEffect::LoseEditability
                && matches!(&d.subject, ConversionSubject::Markup { name, bytes, .. }
            if name == "PlcfFldMom" && bytes.start == sample.start(FIELDS)))
    );
    let at = sample.start(FIELDS);
    put32(&mut sample.table, at, 0);
    invalid(&sample)?;
    for input in [
        &b"\x13A\r"[..],
        b"\x14A\r",
        b"\x15\r",
        b"\x13\x14\x14\x15\r",
    ] {
        invalid(&fields(input))?;
    }
    Ok(())
}

#[test]
fn paragraph_marks_and_control_codes_distinguish_sections_from_manual_breaks() -> Result<()> {
    let mut sample = Sample::simple(b"A\x0cB\x0cC\tD\x0bE\x0eF\x1e\x1f\x01\x08\x07G\r");
    let mut section = Vec::new();
    for cp in [0, 2, uint(&sample.word, 76)?] {
        append32(&mut section, cp);
    }
    for _ in 0..2 {
        append16(&mut section, 0);
        append32(&mut section, u32::MAX as usize);
        section.extend([0; 6]);
    }
    sample.set(SECTIONS, &section);
    let (model, losses, count) = read(&sample.pack()?, 0..3)?;
    assert_eq!(count, 3);
    assert_eq!(
        paragraphs(&model),
        ["A", "B\nC\tD\nE\nF\u{2011}\u{ad}", "G"]
    );
    assert_eq!(
        model.paragraph_properties(model.order()[1])?.breaks,
        [(1, Break::Page), (7, Break::Column)]
    );
    assert!(losses.iter().any(|d| matches!(&d.subject,
        ConversionSubject::Markup { part, bytes, name } if part == WORD && name == "Control" && bytes.len() == 2)));
    let offset = sample.start(SECTIONS);
    put32(&mut sample.table, offset + 4, 3);
    invalid(&sample)
}

#[test]
fn non_body_stories_and_hidden_text_never_leak_into_ordinary_paragraphs() -> Result<()> {
    let mut sample = Sample::simple(b"A1B2\rF\rH\r\r");
    put32(&mut sample.word, 76, 5);
    put32(&mut sample.word, 80, 2);
    put32(&mut sample.word, 84, 2);
    sample.page(
        false,
        TEXT,
        &[
            (TEXT + 1, &[]),
            (TEXT + 2, &[0x3c, 8, 1]),
            (TEXT + 3, &[]),
            (TEXT + 4, &[0, 8, 1]),
            (TEXT + 10, &[]),
        ],
    );
    let bytes = sample.pack()?;
    let (model, losses, count) = read(&bytes, 0..1)?;
    assert_eq!(count, 1);
    assert_eq!(paragraphs(&model), ["AB"]);
    assert!(losses.iter().any(|d| matches!(&d.subject,
        ConversionSubject::Markup { name, bytes, .. } if name == "Subdocument" && *bytes == (TEXT+5..TEXT+10))));
    assert!(
        losses
            .iter()
            .filter(|d| matches!(&d.subject,
        ConversionSubject::Markup { name, .. } if name == "Chpx"))
            .count()
            == 2
    );
    let unread = model.unread().iter();
    let unread = unread.map(|u| (u.kind, u.place, u.bytes.clone()));
    assert_eq!(
        unread.collect::<Vec<_>>(),
        [
            (
                UnreadKind::Note,
                UnreadPlace::After(None),
                TEXT + 5..TEXT + 6
            ),
            (
                UnreadKind::Block,
                UnreadPlace::After(None),
                TEXT + 7..TEXT + 8
            ),
        ]
    );
    put32(&mut sample.word, 80, 3);
    invalid(&sample)
}

#[test]
fn a_label_that_is_not_read_is_recorded_at_its_paragraph() -> Result<()> {
    let mut sample = Sample::simple(b"A\rB\rC\r");
    sample.page(
        true,
        TEXT,
        &[
            (TEXT + 2, &[0, 0, 0x0b, 0x46, 1, 0]),
            (TEXT + 4, &[0, 0, 0x0b, 0x46, 0, 0]),
            (TEXT + 6, &[]),
        ],
    );
    let (model, losses, _) = read(&sample.pack()?, 0..3)?;
    assert!(!losses.is_empty());
    let [label] = model.unread() else { panic!() };
    assert_eq!(label.kind, UnreadKind::Text);
    assert_eq!(label.place, UnreadPlace::Inside(model.order()[0]));
    Ok(())
}

#[test]
fn metadata_probe_checks_encryption_stream_selection_version_and_offsets() -> Result<()> {
    let original = Sample::simple(b"1\r");
    for mask in [0x100, 0x8100] {
        let mut sample = original.clone();
        let flags = word(&sample.word, 10)?;
        put16(&mut sample.word, 10, usize::from(flags) | mask);
        let bytes = sample.pack()?;
        assert_eq!(probe(&bytes), Err(Error::CredentialRequired));
        assert_eq!(read(&bytes, 0..1).err(), Some(Error::CredentialRequired));
    }
    for (at, value) in [(0, 0), (10, 0x1200), (32, 15), (62, 21), (152, 0), (898, 1)] {
        let mut sample = original.clone();
        put16(&mut sample.word, at, value);
        assert!(probe(&sample.pack()?).is_err());
    }
    for (at, value) in [
        (64, 4097),
        (76, 0),
        (154 + CLX * 8, u32::MAX as usize),
        (158 + CLX * 8, 0),
    ] {
        let mut sample = original.clone();
        put32(&mut sample.word, at, value);
        assert_eq!(probe(&sample.pack()?), Err(Error::InvalidPackage));
    }
    let mut old = original.clone();
    put16(&mut old.word, 2, 0x65);
    assert_eq!(probe(&old.pack()?), Err(Error::Unsupported));
    assert_eq!(probe(&[0; 512]), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn corrupt_piece_metadata_and_broken_format_pages_fail_even_beyond_requested_range() -> Result<()> {
    let original = Sample::new(
        0x101,
        true,
        &[
            Piece::packed(TEXT, b"A\r"),
            Piece::unicode(TEXT + 24, "B\r"),
        ],
        &[],
    );
    let clx = original.start(CLX);
    let mut broken = original.clone();
    broken.table[clx] = 3;
    probe(&broken.pack()?)?;
    invalid(&broken)?;
    let second = clx + 5 + 3 * 4 + 8;
    for (at, value) in [
        (clx + 1, 29),
        (clx + 5, 1),
        (clx + 9, 4),
        (clx + 13, 3),
        (second + 2, 4),
        (second + 2, 4095),
        (second + 2, 0x4000_1001),
        (original.start(CHARACTERS) + 8, 8),
        (original.start(PARAGRAPHS), TEXT + 200),
    ] {
        let mut sample = original.clone();
        put32(&mut sample.table, at, value);
        invalid(&sample)?;
    }
    let mut bad_prm = original.clone();
    put16(&mut bad_prm.table, second + 6, 1);
    invalid(&bad_prm)?;
    let mut bad_pcd = original.clone();
    put16(&mut bad_pcd.table, second, 1);
    invalid(&bad_pcd)?;
    for (at, value) in [
        (CHPX + 511, 102),
        (PAPX + 511, 0),
        (CHPX + 8, 1),
        (PAPX + 12, 255),
        (TEXT + 26, 42),
    ] {
        let mut sample = original.clone();
        sample.word[at] = value;
        invalid(&sample)?;
    }
    let mut bad_prl = original.clone();
    bad_prl.page(false, TEXT, &[(TEXT + 28, &[0x70, 0x68, 1])]);
    invalid(&bad_prl)?;
    let mut excessive = original.clone();
    put32(&mut excessive.word, 76, MAX_EXPANDED_BYTES + 1);
    put32(&mut excessive.table, clx + 13, MAX_EXPANDED_BYTES + 1);
    assert_eq!(read(&excessive.pack()?, 0..0).err(), Some(Error::Limit));
    Ok(())
}

#[test]
fn paragraph_flow_uses_signed_twips_and_distinguishes_line_spacing_modes() -> Result<()> {
    let mut sample = Sample::simple(b"A\rB\rC\r");
    sample.set(
        STYLES,
        &stylesheet(&[(
            0,
            paragraph_style(
                0,
                0xfff,
                &[
                    0x05, 0x24, 1, 0x06, 0x24, 1, 0x31, 0x24, 0, 0x5e, 0x84, 0xd0, 2,
                ],
                &[],
            ),
        )]),
    );
    sample.page(
        true,
        TEXT,
        &[
            (
                TEXT + 2,
                &[
                    0, 0, 7, 0x24, 1, 0x5d, 0x84, 0x68, 1, 0x60, 0x84, 0x98, 0xfe, 0x13, 0xa4, 120,
                    0, 0x14, 0xa4, 240, 0, 0x12, 0x64, 0x68, 1, 1, 0,
                ],
            ),
            (
                TEXT + 4,
                &[0, 0, 0x05, 0x24, 0, 0x12, 0x64, 0xd4, 0xfe, 0, 0],
            ),
            (TEXT + 6, &[0, 0, 0x12, 0x64, 240, 0, 0, 0]),
        ],
    );
    let (model, _, _) = read(&sample.pack()?, 0..3)?;
    let first = &model.paragraph_properties(model.order()[0])?.flow;
    assert_eq!(first.start, Some(720));
    assert_eq!(first.end, Some(360));
    assert_eq!(first.first_line, Some(-360));
    assert_eq!((first.before, first.after), (Some(120), Some(240)));
    assert_eq!(first.keep_lines, Some(true));
    assert_eq!(first.keep_next, Some(true));
    assert_eq!(first.widow_control, Some(false));
    assert_eq!(first.page_break_before, Some(true));
    assert_eq!(first.line, Some(LineSpacing::Auto(360)));
    let second = &model.paragraph_properties(model.order()[1])?.flow;
    assert_eq!(second.keep_lines, Some(false));
    assert_eq!(second.line, Some(LineSpacing::Exact(300)));
    assert_eq!(
        model.paragraph_properties(model.order()[2])?.flow.line,
        Some(LineSpacing::AtLeast(240))
    );
    sample.page(true, TEXT, &[(TEXT + 6, &[0, 0, 0x12, 0x64, 0, 0, 2, 0])]);
    invalid(&sample)
}
