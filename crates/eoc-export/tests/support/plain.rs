//! A finished PDF without the compression of its text and objects, so that tests can search all of it.
//! It shares no code with the writer and checks each entry of the index. Pictures, whose streams name
//! decode parameters, stay as they are.
use std::collections::BTreeMap;
use std::io::Read;

fn find(data: &[u8], from: usize, part: &[u8]) -> usize {
    let found = data[from..]
        .windows(part.len())
        .position(|item| item == part);
    from + found.unwrap_or_else(|| panic!("no {:?} after {from}", String::from_utf8_lossy(part)))
}

fn number(text: &str, key: &str) -> usize {
    let (_, rest) = text.split_once(key).unwrap();
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap();
    rest[..end].parse().unwrap()
}

fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut out)
        .unwrap();
    out
}

/// Kind, position and place of each object.
fn index(data: &[u8]) -> Vec<[usize; 3]> {
    let mut row = [0u8; 8];
    let rows = inflate(data);
    assert!(rows.len().is_multiple_of(9));
    rows.chunks(9)
        .map(|packed| {
            assert_eq!(packed[0], 2);
            for (value, change) in row.iter_mut().zip(&packed[1..]) {
                *value = value.wrapping_add(*change);
            }
            let number = |bytes: &[u8]| bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b));
            [number(&row[..1]), number(&row[1..6]), number(&row[6..])]
        })
        .collect()
}

pub fn plain(pdf: &[u8]) -> Vec<u8> {
    const FILTER: &str = " /Filter /FlateDecode";
    let mut at = find(pdf, find(pdf, 0, b"\n") + 1, b"\n") + 1;
    let mut out = pdf[..at].to_vec();
    let mut offsets = BTreeMap::new();
    let mut entries = BTreeMap::from([(0, [0, 0, 65_535])]);
    let trailer = loop {
        let head = find(pdf, at, b" 0 obj\n");
        let id: usize = std::str::from_utf8(&pdf[at..head])
            .unwrap()
            .parse()
            .unwrap();
        assert!(entries.insert(id, [1, at, 0]).is_none(), "{id} twice");
        let body = head + 7;
        assert!(pdf[body..].starts_with(b"<< /Length "), "{id}");
        let open = find(pdf, body, b">>\nstream\n");
        let attributes = std::str::from_utf8(&pdf[body..open]).unwrap();
        let length = number(attributes, "<< /Length ");
        let data = open + 10;
        let end = data + length;
        assert!(pdf[end..].starts_with(b"\nendstream\nendobj\n"), "{id}");
        if attributes.contains("/Type /XRef") {
            let size = number(attributes, "/Size ");
            let found = index(&pdf[data..end]);
            assert!(found.iter().eq(entries.values()) && found.len() == size);
            assert_eq!(entries.keys().last(), Some(&(size - 1)));
            let tail = format!("startxref\n{at}\n%%EOF\n");
            assert_eq!(pdf[end + 18..], *tail.as_bytes());
            let root = number(attributes, "/Root ");
            let info = match attributes.contains("/Info ") {
                true => format!(" /Info {} 0 R", number(attributes, "/Info ")),
                false => String::new(),
            };
            break format!("/Root {root} 0 R{info}");
        }
        if attributes.contains("/Type /ObjStm") {
            let text = inflate(&pdf[data..end]);
            let text = std::str::from_utf8(&text).unwrap();
            let (numbers, objects) = text.split_at(number(attributes, "/First "));
            let numbers: Vec<usize> = numbers
                .split_ascii_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            let count = number(attributes, "/N ");
            assert_eq!(numbers.len(), 2 * count);
            for place in 0..count {
                let own = numbers[2 * place];
                let start = numbers[2 * place + 1];
                let end = numbers.get(2 * place + 3).copied();
                let value = objects[start..end.unwrap_or(objects.len())].trim_end();
                assert!(entries.insert(own, [2, id, place]).is_none(), "{own} twice");
                offsets.insert(own, out.len());
                out.extend_from_slice(format!("{own} 0 obj\n{value}\nendobj\n").as_bytes());
            }
        } else {
            offsets.insert(id, out.len());
            if attributes.contains(FILTER) && !attributes.contains("/DecodeParms") {
                let text = inflate(&pdf[data..end]);
                let rest = attributes.replacen(FILTER, "", 1);
                let (_, rest) = rest.split_once(&format!("/Length {length}")).unwrap();
                let head = format!("{id} 0 obj\n<< /Length {}{rest}>>\nstream\n", text.len());
                out.extend_from_slice(head.as_bytes());
                out.extend_from_slice(&text);
                out.extend_from_slice(b"\nendstream\nendobj\n");
            } else {
                out.extend_from_slice(&pdf[at..end + 18]);
            }
        }
        at = end + 18;
    };
    let first = out.len();
    let size = offsets.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    // The packs have the last numbers, so the objects stay without gaps.
    for (index, (id, offset)) in offsets.into_iter().enumerate() {
        assert_eq!(id, index + 1);
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {size} {trailer} >>\n").as_bytes());
    out.extend_from_slice(format!("startxref\n{first}\n%%EOF\n").as_bytes());
    out
}
