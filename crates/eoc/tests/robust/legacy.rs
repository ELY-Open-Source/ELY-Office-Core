use super::container::cfb;
use super::rng::Rng;
use super::run::Case;

fn put16(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn wide(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

const TEXT: usize = 2048;
const CHARACTERS: usize = 6144;
const PARAGRAPHS: usize = 6656;
const END: usize = 7168;

// [MS-DOC] 2.5.1. Offsets are fixed so that the three format pages stay 512-byte aligned.
struct Word {
    main: Vec<u8>,
    table: Vec<u8>,
}

impl Word {
    fn set(&mut self, index: usize, value: &[u8]) {
        let at = 154 + 8 * index;
        put32(&mut self.main, at, self.table.len());
        put32(&mut self.main, at + 4, value.len());
        self.table.extend(value);
    }

    fn page(&mut self, start: usize, stride: usize, index: usize, ends: &[usize]) {
        let page = &mut self.main[start..start + 512];
        put32(page, 0, TEXT);
        page[511] = ends.len().try_into().unwrap();
        for (n, &end) in ends.iter().enumerate() {
            put32(page, n * 4 + 4, end);
        }
        assert!((ends.len() + 1) * 4 + stride * ends.len() < 511);
        let last = *ends.last().unwrap();
        self.set(
            index,
            &numbers(&[TEXT as u32, last as u32, (start / 512) as u32]),
        );
    }
}

pub fn doc(rng: &mut Rng) -> Case {
    let expect: Vec<String> = (0..1 + rng.below(8)).map(|_| rng.text()).collect();
    let mut data = Vec::new();
    let mut marks = Vec::new();
    for text in &expect {
        data.extend(wide(text));
        data.extend([13, 0]);
        marks.push(TEXT + data.len());
    }
    assert!(TEXT + data.len() <= CHARACTERS);
    let mut out = Word {
        main: vec![0; END],
        table: vec![0; 4],
    };
    let word = &mut out.main;
    put16(word, 0, 0xa5ec);
    put16(word, 2, 0xc1);
    put16(word, 6, 0x0409);
    let one = rng.one_in(2);
    put16(word, 10, 0x10f0 | (usize::from(one) << 9));
    put16(word, 12, 0xbf);
    put16(word, 32, 14);
    put16(word, 62, 22);
    put32(word, 64, END);
    put32(word, 76, data.len() / 2);
    put16(word, 152, 93);
    word[TEXT..TEXT + data.len()].copy_from_slice(&data);
    let mut header = vec![0; 18];
    for (at, value) in [(0, 15), (2, 10), (4, 1), (6, 108), (8, 15)] {
        put16(&mut header, at, value);
    }
    let mut styles = 18u16.to_le_bytes().to_vec();
    styles.extend(header);
    styles.extend([0; 30]);
    out.set(1, &styles);
    out.set(31, &[0; 500]);
    let mut pieces = vec![2];
    pieces.extend(16u32.to_le_bytes());
    pieces.extend(numbers(&[0, data.len() as u32 / 2]));
    pieces.extend([0, 0]);
    pieces.extend((TEXT as u32).to_le_bytes());
    pieces.extend([0, 0]);
    out.set(33, &pieces);
    out.page(CHARACTERS, 1, 12, &marks[marks.len() - 1..]);
    out.page(PARAGRAPHS, 13, 13, &marks);
    let table = if one { "1Table" } else { "0Table" };
    let bytes = cfb(&[("WordDocument".into(), out.main), (table.into(), out.table)]);
    Case::valid(bytes, expect)
}

fn biff(kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
    bytes.extend(payload);
    bytes
}

fn start(kind: u16) -> Vec<u8> {
    let mut data = vec![0, 6];
    data.extend(kind.to_le_bytes());
    data.extend([0xbb, 0x0d, 0xcc, 0x07, 0x41, 0, 0, 0, 6, 0, 0, 0]);
    biff(0x0809, &data)
}

fn cell(kind: u16, row: usize, column: usize, value: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    for n in [row, column, 0] {
        data.extend((n as u16).to_le_bytes());
    }
    data.extend(value);
    biff(kind, &data)
}

// [MS-XLS] 2.1.7.20. BoundSheet8 holds the stream position of each sheet, filled in after layout.
pub fn xls(rng: &mut Rng) -> Case {
    let mut expect = Vec::new();
    let mut sheets = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let mut rows = Vec::new();
        let count = rng.below(6);
        for row in 0..count {
            for column in 0..rng.below(5) {
                rows.extend(match rng.below(4) {
                    0 => {
                        let text = rng.text();
                        let mut value = (text.encode_utf16().count() as u16).to_le_bytes().to_vec();
                        value.push(1);
                        value.extend(wide(&text));
                        expect.push(text);
                        cell(0x0204, row, column, &value)
                    }
                    1 => cell(0x0205, row, column, &[rng.below(2) as u8, 0]),
                    2 => {
                        let value = rng.between(-100_000, 100_000) as i32;
                        cell(0x027e, row, column, &((value << 2) | 3).to_le_bytes())
                    }
                    _ => {
                        let value = rng.between(-100_000, 100_000) as f64 / 8.0;
                        cell(0x0203, row, column, &value.to_le_bytes())
                    }
                });
            }
        }
        let mut bounds = numbers(&[0, count as u32]);
        bounds.extend([0, 0, if count == 0 { 0 } else { 5 }, 0, 0, 0]);
        let mut sheet = start(0x0010);
        sheet.extend(biff(0x0081, &[0xc1, 0x04]));
        sheet.extend(biff(0x0200, &bounds));
        sheet.extend(rows);
        sheet.extend(biff(0x023e, &[0; 18]));
        sheet.extend(biff(0x000a, &[]));
        sheets.push(sheet);
    }
    let mut stream = start(0x0005);
    stream.extend(biff(0x0042, &1200u16.to_le_bytes()));
    stream.extend(biff(0x003d, &[0; 18]));
    stream.extend(biff(0x00e0, &[0; 20]));
    let mut pointers = Vec::new();
    for index in 0..sheets.len() {
        pointers.push(stream.len() + 4);
        stream.extend(biff(
            0x0085,
            &[0, 0, 0, 0, 0, 0, 2, 0, b'S', b'1' + index as u8],
        ));
    }
    stream.extend(biff(0x000a, &[]));
    for (at, sheet) in pointers.into_iter().zip(sheets) {
        let position = stream.len();
        put32(&mut stream, at, position);
        stream.extend(sheet);
    }
    Case::valid(cfb(&[("Workbook".into(), stream)]), expect)
}

fn record(kind: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = flags.to_le_bytes().to_vec();
    bytes.extend(kind.to_le_bytes());
    bytes.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    bytes.extend(data);
    bytes
}

fn group(kind: u16, children: &[Vec<u8>]) -> Vec<u8> {
    record(kind, 15, &children.concat())
}

fn page(number: u32, master: bool, shapes: &[Vec<u8>]) -> Vec<u8> {
    let mut header = vec![0; 24];
    if !master {
        put32(&mut header, 12, 0x8000_0001);
        put16(&mut header, 20, 2);
    }
    let mut show = [0; 16];
    show[10] = 1;
    let mut tree = group(
        0xf004,
        &[
            record(0xf009, 1, &numbers(&[0, 0, 5760, 4320])),
            record(0xf00a, 2, &numbers(&[number * 1024, 5])),
        ],
    );
    tree.extend(shapes.concat());
    let count = shapes.len() as u32;
    let ids = record(
        0xf008,
        (number as u16) << 4,
        &numbers(&[1 + count, number * 1024 + count]),
    );
    let drawing = group(0xf002, &[ids, record(0xf003, 15, &tree)]);
    group(
        if master { 0x3f8 } else { 0x3ee },
        &[
            record(0x3ef, 2, &header),
            record(0x3f9, 0, &show),
            group(0x40c, &[drawing]),
            record(0x7f0, 16, &[0; 32]),
        ],
    )
}

fn textbox(id: u32, rng: &mut Rng, text: &str) -> Vec<u8> {
    let (left, top) = (rng.between(0, 2000) as i16, rng.between(0, 2000) as i16);
    let (right, bottom) = (
        left + 1 + rng.below(2000) as i16,
        top + 1 + rng.below(2000) as i16,
    );
    let anchor: Vec<_> = [top, left, right, bottom]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    group(
        0xf004,
        &[
            record(0xf00a, (0xca << 4) | 2, &numbers(&[id, 0xa00])),
            record(0xf010, 0, &anchor),
            group(
                0xf00d,
                &[
                    record(0xf9f, 0, &numbers(&[4])),
                    record(0xfa0, 0, &wide(text)),
                ],
            ),
        ],
    )
}

// [MS-PPT] 2.1.2. One save: persist objects, their directory, then the user edit that names them.
pub fn ppt(rng: &mut Rng) -> Case {
    let count = 1 + rng.below(3) as u32;
    let mut expect = Vec::new();
    let mut slides = Vec::new();
    for number in 2..2 + count {
        let shapes: Vec<_> = (1..=rng.below(4) as u32)
            .map(|index| {
                let text = rng.text();
                let shape = textbox(number * 1024 + index, rng, &text);
                expect.push(text);
                shape
            })
            .collect();
        slides.push(page(number, false, &shapes));
    }
    let mut header = [0; 40];
    for (at, value) in [
        (0, 5760),
        (4, 4320),
        (8, 4320),
        (12, 5760),
        (16, 1),
        (20, 1),
    ] {
        put32(&mut header, at, value);
    }
    put16(&mut header, 32, 1);
    let mut font = [0; 68];
    font[..10].copy_from_slice(&wide("Arial"));
    let list: Vec<_> = (0..count)
        .map(|n| record(0x3f3, 0, &numbers(&[n + 3, 4, 0, 256 + n, 0])))
        .collect();
    let document = group(
        0x3e8,
        &[
            record(0x3e9, 1, &header),
            group(0x3f2, &[group(0x7d5, &[record(0xfb7, 0, &font)])]),
            group(
                0x40b,
                &[group(
                    0xf000,
                    &[record(0xf006, 0, &numbers(&[(count + 2) * 1024, 1, 1, 1]))],
                )],
            ),
            record(
                0xff0,
                0x1f,
                &record(0x3f3, 0, &numbers(&[2, 4, 0, 0x8000_0001, 0])),
            ),
            group(0xff0, &list),
            record(0x3ea, 0, &[]),
        ],
    );
    let mut stream = Vec::new();
    let mut entries = vec![((2 + count) << 20) | 1];
    for item in [document, page(1, true, &[])].into_iter().chain(slides) {
        entries.push(stream.len() as u32);
        stream.extend(item);
    }
    let directory = stream.len() as u32;
    stream.extend(record(0x1772, 0, &numbers(&entries)));
    let edit = stream.len() as u32;
    stream.extend(record(
        0xff5,
        0,
        &numbers(&[256, 0x0300_0000, 0, directory, 1, 3 + count, 0]),
    ));
    let mut user = numbers(&[20, 0xe391_c05f, edit, 0x03f4_0001, 3]);
    user.push(b'A');
    user.extend(8u32.to_le_bytes());
    let mut current = record(0xff6, 0, &user);
    current.extend(wide("A"));
    let bytes = cfb(&[
        ("Current User".into(), current),
        ("PowerPoint Document".into(), stream),
    ]);
    Case::valid(bytes, expect)
}
