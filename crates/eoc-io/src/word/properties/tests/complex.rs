//! The second set of size, weight and slant that Word keeps for runs of complex scripts.
use super::*;
use crate::opc::{Opc, attach_word_xml};

const ANSWERS: &str = include_str!("../../../../../../tests/word/runs/styles.tsv");

/// The properties of the styles in `bench/office/word_run_styles.py`.
const STYLES: [(&str, &str); 9] = [
    ("szCs", r#"<w:szCs w:val="40"/>"#),
    ("sz", r#"<w:sz w:val="40"/>"#),
    ("bCs", "<w:bCs/>"),
    ("b", "<w:b/>"),
    ("iCs", "<w:iCs/>"),
    ("i", "<w:i/>"),
    (
        "all",
        r#"<w:b/><w:bCs/><w:i/><w:iCs/><w:sz w:val="40"/><w:szCs w:val="48"/>"#,
    ),
    ("rtl", r#"<w:sz w:val="40"/><w:szCs w:val="48"/><w:rtl/>"#),
    (
        "cs",
        r#"<w:bCs/><w:sz w:val="40"/><w:szCs w:val="48"/><w:cs/>"#,
    ),
];

/// Table styles, and how Word 16.0.20625.20254 shows right-to-left runs in them: without a paragraph style,
/// in the one named "szCs" and in the one named "bCs".
const TABLES: [(&str, &str, [&str; 3]); 7] = [
    ("none", "", ["14-", "20-", "14b"]),
    ("sz", r#"<w:sz w:val="18"/>"#, ["14-", "20-", "14b"]),
    ("szCs", r#"<w:szCs w:val="36"/>"#, ["18-", "20-", "18b"]),
    (
        "sizes",
        r#"<w:sz w:val="18"/><w:szCs w:val="36"/>"#,
        ["18-", "20-", "18b"],
    ),
    ("b", "<w:b/>", ["14-", "20-", "14b"]),
    ("bCs", "<w:bCs/>", ["14b", "20b", "14-"]),
    ("bold", "<w:b/><w:bCs/>", ["14b", "20b", "14-"]),
];

fn sheet(w: &str) -> String {
    let mut styles = String::new();
    for kind in ["paragraph", "character"] {
        for (name, properties) in STYLES {
            styles += &format!(
                r#"<w:style w:type="{kind}" w:customStyle="1" w:styleId="{kind}-{name}"><w:name w:val="{kind}-{name}"/><w:rPr>{properties}</w:rPr></w:style>"#
            );
        }
    }
    for (name, properties, _) in TABLES {
        styles += &format!(
            r#"<w:style w:type="table" w:customStyle="1" w:styleId="table-{name}"><w:name w:val="table-{name}"/><w:rPr>{properties}</w:rPr></w:style>"#
        );
    }
    format!(
        r#"<w:styles xmlns:w="{w}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="20"/><w:szCs w:val="28"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{styles}<w:style w:type="paragraph" w:customStyle="1" w:styleId="paragraph-below"><w:name w:val="paragraph-below"/><w:basedOn w:val="paragraph-all"/><w:rPr><w:bCs w:val="0"/><w:szCs w:val="24"/></w:rPr></w:style></w:styles>"#
    )
}

fn direct(name: &str) -> String {
    match name.split_once('=') {
        Some((name, value)) => format!(r#"<w:{name} w:val="{value}"/>"#),
        None if name == "-" => String::new(),
        None => format!("<w:{name}/>"),
    }
}

fn paragraph(cells: &[&str]) -> String {
    let &[paragraph, character, own, switch, ..] = cells else {
        panic!("{cells:?}");
    };
    let style = |tag: &str, kind: &str, name: &str| {
        (name != "-").then(|| format!(r#"<w:{tag} w:val="{kind}-{name}"/>"#))
    };
    let of_paragraph = style("pStyle", "paragraph", paragraph);
    let of_paragraph = of_paragraph.map_or_else(String::new, |s| format!("<w:pPr>{s}</w:pPr>"));
    let of_run = style("rStyle", "character", character).unwrap_or_default();
    let fonts = r#"w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas" w:cs="Courier New""#;
    format!(
        r#"<w:p>{of_paragraph}<w:r><w:rPr>{of_run}<w:rFonts {fonts}/>{}{}</w:rPr><w:t xml:space="preserve">AB אב 12</w:t></w:r></w:p>"#,
        direct(own),
        direct(switch),
    )
}

/// Size and style of a letter as the answers write them.
fn look(model: &Model, id: ObjectId, letter: char) -> Result<String> {
    let target = EditTarget::Object(id);
    let at = target.text(model)?.find(letter).unwrap();
    let formats = model.layout_formats(target)?;
    let format = &formats
        .iter()
        .find(|run| run.bytes.contains(&at))
        .unwrap()
        .format;
    let style = match [format.bold, format.italic].map(|value| value == Some(true)) {
        [true, true] => "bi",
        [true, false] => "b",
        [false, true] => "i",
        [false, false] => "-",
    };
    let size = format.font_size_hundredths_pt.unwrap().get() / 100;
    Ok(format!("{size}{style}"))
}

fn styled(body: &str) -> Result<(Package, Document)> {
    let class = Transitional;
    let mut parts = crate::opc::unstyled(class)?;
    parts.set(MAIN, xml_document(class, body))?;
    let base = parts.clone();
    attach_word_xml(
        &Opc::open(&base)?,
        &mut parts,
        "styles",
        sheet(class.word()),
    )?;
    Package::open(&parts.encode()?)
}

#[test]
fn defaults_and_styles_hand_both_sets_down_as_word_does() -> Result<()> {
    let rows: Vec<Vec<_>> = ANSWERS
        .lines()
        .skip(2)
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 373);
    let body: String = rows.iter().map(|cells| paragraph(cells)).collect();
    let (_, doc) = styled(&body)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    let mut wrong = Vec::new();
    for (cells, &id) in rows.iter().zip(model.order()) {
        let ours = ['A', 'א', '1'].map(|letter| look(model, id, letter));
        let ours = ours.into_iter().collect::<Result<Vec<_>>>()?;
        if ours != cells[4..] {
            wrong.push(format!("{cells:?} {ours:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
    Ok(())
}

#[test]
fn an_edit_of_a_complex_run_goes_over_what_its_style_says() -> Result<()> {
    let (package, doc) = styled(&paragraph(&["all", "-", "-", "rtl"]))?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    assert_eq!(look(before.model(), id, 'א')?, "24b");
    let after = doc.edit(before.version(), |tx| {
        let format = Format {
            bold: Some(false),
            font_size_hundredths_pt: NonZeroU32::new(900),
            ..Format::default()
        };
        tx.set_text_format(id, 0.."AB אב 12".len(), format)
    })?;
    assert_eq!(look(after.model(), id, 'א')?, "9-");
    let (_, again) = Package::open(&package.encode(&after)?)?;
    let snapshot = again.snapshot()?;
    let model = snapshot.model();
    assert_eq!(look(model, model.order()[0], 'א')?, "9-");
    Ok(())
}

#[test]
fn a_table_style_hands_both_sets_down_as_word_does() -> Result<()> {
    let mut body = String::new();
    for (name, ..) in TABLES {
        let cells = ["-", "szCs", "bCs"].map(|style| {
            let text = paragraph(&[style, "-", "-", "rtl"]);
            format!("<w:tc><w:p/>{text}</w:tc>")
        });
        let grid = "<w:gridCol/>".repeat(3);
        body += &format!(
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="table-{name}"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid><w:tr>{}</w:tr></w:tbl><w:p/>"#,
            cells.concat()
        );
    }
    let (_, doc) = styled(&body)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    let tables: Vec<_> = model.order().iter().step_by(2).collect();
    assert_eq!(tables.len(), TABLES.len());
    for (&&table, (name, _, expected)) in tables.iter().zip(TABLES) {
        for (column, expected) in (0u32..).zip(expected) {
            let cell = eoc_model::CellAddress {
                table,
                row: 0,
                column,
            };
            let id = model.story(cell)?[1];
            assert_eq!(look(model, id, 'א')?, expected, "{name} {column}");
        }
    }
    Ok(())
}
