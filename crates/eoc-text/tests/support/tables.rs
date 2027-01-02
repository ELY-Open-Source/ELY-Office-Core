//! Test fonts with other tables than the fixture they are made from.

/// The font without some of its tables and with others.
pub fn rebuilt(font: &[u8], dropped: &[&[u8; 4]], added: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let long = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let mut tables: Vec<(&[u8], &[u8])> = (0..count)
        .map(|index| 12 + 16 * index)
        .map(|at| {
            let start = long(at + 8);
            (&font[at..at + 4], &font[start..start + long(at + 12)])
        })
        .filter(|(name, _)| !dropped.iter().any(|tag| tag.as_slice() == *name))
        .collect();
    tables.extend(added.iter().map(|(tag, table)| (tag.as_slice(), *table)));
    tables.sort_unstable_by_key(|(name, _)| *name);
    let mut out = font[..4].to_vec();
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut place = 12 + 16 * tables.len();
    for (name, data) in &tables {
        out.extend(*name);
        out.extend([0; 4]);
        out.extend((place as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        place += data.len().next_multiple_of(4);
    }
    for (_, data) in tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

pub fn words(values: &[u16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// The letter `glyph` in two colours: `back` in red under `front` in half clear blue.
#[allow(dead_code)] // Only some of the tests that share this file need colours.
pub fn colored(font: &[u8], glyph: u16, [back, front]: [u16; 2]) -> Vec<u8> {
    let layers = words(&[0, 1, 0, 14, 0, 20, 2, glyph, 0, 2, back, 0, front, 1]);
    let mut colors = words(&[0, 2, 1, 2, 0, 14, 0]);
    colors.extend([0, 0, 255, 255, 255, 0, 0, 128]);
    let dropped: [&[u8; 4]; 3] = [b"fvar", b"gvar", b"HVAR"];
    rebuilt(font, &dropped, &[(b"COLR", &layers), (b"CPAL", &colors)])
}

/// The font under the characters `signs` only, each shown by the glyph of the letter beside it.
#[allow(dead_code)] // Only some of the tests that share this file need other characters.
pub fn renamed(font: &[u8], signs: &[(char, char)]) -> Vec<u8> {
    let face = ttf_parser::Face::parse(font, 0).unwrap();
    let mut groups = signs.to_vec();
    groups.sort_unstable();
    let long = |value: u32| [(value >> 16) as u16, value as u16];
    let mut table = vec![0, 1, 3, 10, 0, 12, 12, 0];
    table.extend(long(16 + 12 * groups.len() as u32));
    table.extend([0, 0]);
    table.extend(long(groups.len() as u32));
    for (sign, letter) in groups {
        let glyph = face.glyph_index(letter).unwrap();
        table.extend(long(sign.into()));
        table.extend(long(sign.into()));
        table.extend(long(glyph.0.into()));
    }
    let dropped: [&[u8; 4]; 4] = [b"cmap", b"fvar", b"gvar", b"HVAR"];
    rebuilt(font, &dropped, &[(b"cmap", &words(&table))])
}
