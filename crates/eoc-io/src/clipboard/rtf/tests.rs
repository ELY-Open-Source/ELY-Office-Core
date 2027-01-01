use eoc_model::{
    Alignment, BorderStyle, ClipContent, LineSpacing, Marker, Model, NumberFormat, Object,
    ReferenceKind, Shape, VerticalAlign,
};

use super::super::Rtf;
use super::super::tests::{
    Found, bytes, check_word_chapters, check_word_lists, clip, content, labels, losses, outline,
};
use super::*;

fn try_read(source: &[u8]) -> Option<Found> {
    super::read(source).unwrap().map(Found::from)
}

fn read(source: &str) -> Found {
    try_read(source.as_bytes()).unwrap()
}

/// A body between the usual head and the closing brace.
fn document(body: &str) -> String {
    format!(
        r"{{\rtf1\adeflang1025\ansi\ansicpg1252\uc1\adeff0\deff0\stshfdbch31505\deflang1033{{\fonttbl{{\f0\fbidi \froman\fcharset0\fprq2{{\*\panose 02020603050405020304}}Times New Roman;}}{{\f3\fbidi \froman\fcharset2\fprq2 Symbol;}}{{\f11\fmodern\fcharset128 MS Mincho{{\*\falt \'82\'6c\'82\'72 \'96\'be\'92\'a9}};}}}}{{\colortbl;\red0\green0\blue0;\red255\green0\blue0;\red255\green255\blue0;}}{{\*\defchp \fs22 }}{{\stylesheet{{\ql Normal;}}}}{{\*\generator Microsoft Word 10.0;}}{{\info{{\author Name}}}}{body}}}"
    )
}

const LISTS: &str = r"{\*\listtable{\list\listtemplateid1\listhybrid{\listlevel\levelnfc0\levelnfcn0\leveljc0\leveljcn0\levelfollow0\levelstartat3\levelspace0\levelindent0{\leveltext\leveltemplateid67698703\'02\'00.;}{\levelnumbers\'01;}\rtlch\fcs1 \af0 \ltrch\fcs0 \fi-360\li720\lin720 }{\listlevel\levelnfc4\levelnfcn4\leveljc0\levelfollow0\levelstartat1{\leveltext\leveltemplateid67698713\'04(\'00.\'01;}{\levelnumbers\'02\'04;}\fi-360\li1440 }{\listname ;}\listid77}{\list{\listlevel\levelnfc23\levelnfcn23\levelstartat1{\leveltext\'01\u-3913 ?;}{\levelnumbers;}\f3\fi-360\li720 }\listid78}}{\*\listoverridetable{\listoverride\listid77\listoverridecount0\ls1}{\listoverride\listid78\listoverridecount0\ls2}{\listoverride\listid77\listoverridecount1{\lfolevel\listoverridestartat\levelstartat8}\ls3}}";

#[test]
fn word_text_keeps_formats_paragraphs_and_links() {
    let found = read(&document(
        r#"\pard\plain \ltrpar\qc \li720\ri0\fi-360\sb120\sa160\sl259\slmult1\widctlpar\outlinelevel1\rin0\lin720 \rtlch\fcs1 \af0 \ltrch\fcs0 \fs22\lang1033 {\rtlch\fcs1 \af0 \ltrch\fcs0 \b\insrsid1 One}{\cf2\highlight3  two\super 2}{\field{\*\fldinst {HYPERLINK "https://a.example/?a=1&b=2" \\o "tip"}}{\fldrslt {\ul link}}}{\i0 \line\tab \'e9\u8364 \'80\u-10179 ?\u-8704 ?\~\_x}
\par \pard\plain \sl-240 last"#,
    ));
    assert_eq!(
        outline(&found),
        [
            "One two2link\n\t\u{e9}\u{20ac}\u{1f600}\u{a0}\u{2011}x",
            "last"
        ]
    );
    assert_eq!(losses(&found), ["underline"]);
    assert_eq!(bytes(&found), [None, Some(0..4)]);
    let model = found.model();
    let runs = model.text_formats(found.order[0]).unwrap();
    let get = |at: usize| {
        let run = runs.iter().find(|run| run.bytes.contains(&at)).unwrap();
        run.format.clone()
    };
    assert_eq!(get(0).bold, Some(true));
    assert_eq!(get(0).font_family.as_deref(), Some("Times New Roman"));
    assert_eq!(get(0).font_size_hundredths_pt, NonZeroU32::new(1100));
    assert_eq!(
        (get(4).color_rgb, get(4).highlight_rgb, get(4).script),
        (Some([255, 0, 0]), Some([255, 255, 0]), None)
    );
    assert_eq!(get(7).script, Some(Script::Superscript));
    let format = model.paragraph_format(found.order[0]).unwrap();
    assert_eq!(format.alignment, Some(Alignment::Center));
    assert_eq!(format.heading_level.map(|level| level.get()), Some(2));
    let properties = model.paragraph_properties(found.order[0]).unwrap();
    let flow = &properties.flow;
    assert_eq!(
        (
            flow.start,
            flow.end,
            flow.first_line,
            flow.before,
            flow.after,
            flow.line
        ),
        (
            Some(720),
            None,
            Some(-360),
            Some(120),
            Some(160),
            Some(LineSpacing::Auto(259))
        )
    );
    assert_eq!(properties.references.len(), 1);
    assert_eq!(properties.references[0].bytes, 8..12);
    assert_eq!(
        properties.references[0].kind,
        ReferenceKind::Hyperlink("https://a.example/?a=1&b=2".into())
    );
    let last = &model.paragraph_properties(found.order[1]).unwrap().flow;
    assert_eq!(last.line, Some(LineSpacing::Exact(240)));
}

#[test]
fn lists_come_from_the_tables_and_old_ones_from_their_marks() {
    let item = |list: u8, level: u8, text: &str| {
        format!(
            r"{{\listtext\pard\plain\ltrpar \f3 x\tab}}\pard\plain \li720\ls{list}\ilvl{level} {text}\par "
        )
    };
    let body = [
        LISTS,
        &item(1, 0, "a"),
        &item(1, 1, "b"),
        &item(1, 0, "c"),
        &item(2, 0, "d"),
        &item(3, 0, "e"),
        &item(1, 0, "f"),
        r"\pard {\pntext\f3\'B7\tab}{\*\pn\pnlvlblt\pnf3{\pntxtb\'B7}}g\par {\pntext\f3\'B7\tab}h\par",
        r"\pard {\pntext\f0 5)\tab}{\*\pn\pnlvlbody\pnstart5\pndec}i\par \pard j\par",
        &item(9, 0, "k"),
    ]
    .concat();
    let found = read(&document(&body));
    assert_eq!(
        outline(&found),
        ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"]
    );
    assert_eq!(losses(&found), [""; 0]);
    let numbering = |index: usize| {
        let properties = found.model().paragraph_properties(found.order[index]);
        properties.unwrap().flow.numbering.clone()
    };
    let (first, second) = (numbering(0).unwrap(), numbering(1).unwrap());
    assert_eq!((first.level, second.level), (0, 1));
    assert_eq!(first.levels[0].pattern, "%1.");
    assert_eq!(first.levels[0].start, 3);
    assert_eq!(second.levels[1].pattern, "(%1.%2");
    assert_eq!(
        second.levels[1].marker,
        Marker::Number(NumberFormat::LowerLetter)
    );
    assert_eq!(first.instance, numbering(5).unwrap().instance);
    assert_ne!(first.instance, numbering(4).unwrap().instance);
    assert_eq!(numbering(4).unwrap().levels[0].start, 8);
    for bullet in [3, 6, 7] {
        let numbering = numbering(bullet).unwrap();
        assert_eq!(numbering.levels[0].pattern, "\u{2022}");
    }
    assert_eq!(numbering(8).unwrap().levels[0].pattern, "%1)");
    assert_eq!(numbering(9), None);
}

/// From an outline that PowerPoint 16 saved.
const OUTLINE: &str = r"{\rtf1\ansi\ansicpg1252\lnbrkrule
{\fonttbl
{\f2\fnil\fcharset1\fprq0 Aptos;}
{\f3\fnil\fcharset0\fprq0 Arial;}
}
{\colortbl;
\red0\green0\blue0;
\red255\green0\blue0;
}
{\stylesheet
{\s1\li360\fi-360\kerning24\fs56\lang1033\level1 heading 1;}
}
\pard\plain\ltrpar\s1\li360\fi-360\kerning24\fs56\lang1033\li0\fi0 {\fs88\cf1 Title of it}{\fs88\cf1 \par 
}\pard\plain\ltrpar\s2\li1080\fi-360\kerning24\fs48\lang1033\li360 {\pntext\pard\plain\f3\fs56 \'95\tab}{\*\pn\pnlvlblt\pnf3\pnfs56{\pntxtb \'95}}{\b\fs56\cf1 Fir}{\fs56\cf1 st\par 
}\pard\plain\ltrpar\s3\li1800\fi-360\kerning24\fs40\lang1033\li1080 {\pntext\pard\plain\f3\fs48 \'95\tab}{\*\pn\pnlvlblt\pnf3\pnfs48{\pntxtb \'95}}{\fs48\cf1 Second level\par 
}\pard\plain\ltrpar\s2\li1080\fi-360\kerning24\fs48\lang1033\li360 {\pntext\pard\plain\f3\fs56 \'95\tab}{\*\pn\pnlvlblt\pnf3\pnfs56{\pntxtb \'95}}{\fs56\cf2 Th}{\fs56\cf1 ird\line soft break\par 
}\pard\plain\ltrpar\s2\li1080\fi-360\kerning24\fs48\lang1033\li810\fi-810 {\pntext\pard\plain\f3\fs56 \'95\tab}{\*\pn\pnlvlblt\pnf3\pnfs56{\pntxtb \'95}}{\fs56\cf1 Number one\par 
}
}
";

#[test]
fn an_outline_of_powerpoint_keeps_its_levels() {
    let found = read(OUTLINE);
    assert_eq!(
        outline(&found),
        [
            "Title of it",
            "First",
            "Second level",
            "Third\nsoft break",
            "Number one"
        ]
    );
    assert_eq!(losses(&found), [""; 0]);
    let level = |index: usize| {
        let properties = found.model().paragraph_properties(found.order[index]);
        let numbering = properties.unwrap().flow.numbering.as_ref()?;
        Some((numbering.instance.clone(), numbering.level))
    };
    let (list, first) = level(1).unwrap();
    assert_eq!(level(0), None);
    assert_eq!(first, 0);
    assert_eq!(level(2), Some((list.clone(), 1)));
    assert_eq!(level(3), Some((list.clone(), 0)));
    assert_eq!(level(4), Some((list, 0)));
}

const ROWS: &str = r"\trowd \irow0\ts11\trgaph108\trleft-108\trhdr\trrh400\clvmgf\clvertalc\clbrdrt\brdrs\brdrw10 \clbrdrl\brdrnone \clcbpat3\cltxlrtb\clftsWidth3\clwWidth1000 \cellx1000\clvertalt\cellx3000
\pard\plain \qr\intbl {a\cell }\pard \intbl b\par c\cell \row
\trowd \trgaph108\trleft-108\clvmrg\cellx1010\clvertalb\cellx2000\cellx3000
\pard \intbl \cell d\cell e\par \pard\intbl\itap2 n\nestcell m\nestcell {\*\nesttableprops\trowd\cellx500\cellx900\nestrow}{\nonesttables\par}\pard\intbl\itap1\cell \row
\pard after\par ";

#[test]
fn tables_keep_merges_looks_and_inner_tables() {
    let found = read(&document(ROWS));
    assert_eq!(
        outline(&found),
        ["[0,0+2x1=a|0,1+1x2=b\nc|1,1+1x1=d|1,2+1x1=e]", "after"]
    );
    assert_eq!(losses(&found), [""; 0]);
    let Object::Table(table) = found.model().object(found.order[0]).unwrap() else {
        panic!()
    };
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.widths, [1108, 1000, 1000]);
    assert_eq!((layout.header_rows, layout.rows[&0].height), (1, Some(400)));
    let first = &layout.cells[&(0, 0)];
    assert_eq!(first.fill, Some([255, 255, 0]));
    assert_eq!(first.vertical, VerticalAlign::Center);
    assert_eq!(first.horizontal, Some(Alignment::End));
    let top = first.borders[0].unwrap();
    assert_eq!((top.width_eighth_pt, top.style), (4, BorderStyle::Single));
    assert_eq!(first.borders[3], None);
    let (at, inner) = &layout.cells[&(1, 2)].nested[0];
    assert_eq!((*at, inner.columns()), (1, 2));
    assert_eq!(inner.cell(0, 1).unwrap().text, "m");
}

#[test]
fn rows_without_their_definition_or_end_still_form_a_table() {
    for (body, expected) in [
        (
            r"\pard\intbl a\cell b\cell\row\pard c",
            vec!["[0,0+1x1=a|0,1+1x1=b]", "c"],
        ),
        (
            r"\trowd\cellx1000\pard\intbl a\cell b",
            vec!["[0,0+1x1=a|0,1+1x1=b]"],
        ),
        (
            r"\trowd\cellx0\cellx-5\cellx1 a\cell b\cell\row",
            vec!["[0,0+1x1=a\nb]"],
        ),
        (
            r"\trowd\clmgf\cellx1000\clmrg\cellx2000\pard\intbl a\cell b\cell\row\trowd\cellx1000\cellx2000 c\cell d\cell\row",
            vec!["[0,0+1x2=a\nb|1,0+1x1=c|1,1+1x1=d]"],
        ),
        (r"\cell\row", vec!["[0,0+1x1=]"]),
    ] {
        assert_eq!(outline(&read(&document(body))), expected, "{body}");
    }
}

const PIXEL: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da6364f8cf500f00038601805a347d6b0000000049454e44ae426082";

#[test]
fn pictures_keep_size_cuts_and_description() {
    let body = format!(
        r"\pard a{{\*\shppict{{\pict{{\*\picprop{{\sp{{\sn shapeType}}{{\sv 75}}}}{{\sp{{\sn wzDescription}}{{\sv A dot}}}}}}\picscalex50\picscaley100\piccropl100\picw1\pich1\picwgoal400\pichgoal200\pngblip\bliptag1{{\*\blipuid 00ff}}{PIXEL}}}}}{{\nonshppict{{\pict\wmetafile8 0100}}}}b\par {{\pict\wmetafile8\picw10\pich10 0000}}{{\pict\pngblip zz}}"
    );
    let found = read(&document(&body));
    assert_eq!(outline(&found), ["ab", "<A dot>"]);
    assert_eq!(losses(&found), ["pict", "pict"]);
    let Object::Drawing(drawing) = found.model().object(found.order[1]).unwrap() else {
        panic!()
    };
    assert_eq!(
        (drawing.width_emu, drawing.height_emu),
        (150 * 635, 200 * 635)
    );
    let Shape::Picture(picture) = &drawing.shape else {
        panic!()
    };
    assert_eq!((picture.crop.left(), picture.crop.right()), (25_000, 0));
    assert_eq!(
        found.model().picture_anchor(found.order[1]).unwrap(),
        Some((found.order[0], 1))
    );
}

#[test]
fn other_writers_and_code_pages_are_read() {
    for (source, expected) in [
        // WordPad
        (
            r"{\rtf1\ansi\deff0\nouicompat{\fonttbl{\f0\fnil\fcharset0 Calibri;}}{\*\generator Riched20 10.0}\viewkind4\uc1 \pard\sl276\slmult1\f0\fs22\lang9 a\b b\b0\par }",
            &["ab"][..],
        ),
        // Text in Unicode beside an older form, and a code page of two bytes
        (
            r"{\rtf1\ansi{\fonttbl{\f11\fcharset128 M;}}{\upr{x}{\*\ud{\u19968 ?}}}\f11\'88\'ea\'83\'7b\uc2\u20108\'93\'f1!}",
            &["\u{4e00}\u{4e00}\u{30dc}\u{4e8c}!"],
        ),
        ("{\\rtf1\\mac a\\\nb\\'8e}", &["a", "b\u{e9}"]),
        (
            r"{\rtf1\ansi{\object\objemb{\*\objdata 00}{\result R}}x{\*\bkmkstart b}{\*\unknown{z}}y}",
            &["Rxy"],
        ),
        (
            r"{\rtf1 a{\v h}\deleted d\deleted0 b{\footnote note}c}",
            &["abc"],
        ),
    ] {
        assert_eq!(outline(&read(source)), expected, "{source}");
    }
    let found = read(
        r"{\rtf1{\object{\result R}}{\*\bkmkstart b}{\footnote n}{\field{\*\fldinst PAGE}{\fldrslt 1}}{\field{\*\fldinst HYPERLINK javascript:x()}{\fldrslt 2}}}",
    );
    assert_eq!(outline(&found), ["R12"]);
    assert_eq!(
        losses(&found),
        ["object", "bkmkstart", "footnote", "field", "field"]
    );
}

#[test]
fn damage_costs_only_itself() {
    for (source, expected, lost) in [
        (r"{\rtf1 a\'zzb", "azb", &["syntax"][..]),
        (r"{\rtf1 a{\b b", "ab", &[]),
        (r"{\rtf1 a}garbage{", "a", &[]),
        (
            r"{\rtf1{\fonttbl{\f0 A{\f0 B;}\f1;}}{\colortbl x\red999;}\f9\cf9 a}",
            "a",
            &[],
        ),
        (r"{\rtf1 a\u55357 b\u-1 ?\u99999999 ?c}", "a\u{fffd}c", &[]),
        (r"{\rtf1\ansicpg932\'81", "\u{fffd}", &["syntax"]),
        (r"{\rtf1 a\bin99 b}", "ab", &["syntax"]),
        (r"{\rtf1\ls5\ilvl99 a\li99999999 b}", "ab", &[]),
    ] {
        let found = read(source);
        assert_eq!(outline(&found).concat(), expected, "{source}");
        assert_eq!(losses(&found), lost, "{source}");
    }
    for nothing in [
        r"{\rtf1}",
        r"{\rtf1{\info a}\pard}",
        r"{\rtf1{\*\x a}{\v h}}",
    ] {
        assert!(try_read(nothing.as_bytes()).is_none(), "{nothing}");
    }
    for wrong in ["", "{", "text", r"{\rtf2 a}", r"{\rt"] {
        assert!(super::read(wrong.as_bytes()).is_err(), "{wrong}");
    }
    let deep = format!(r"{{\rtf1 a{}b{}c}}", "{".repeat(5000), "}".repeat(5000));
    let found = read(&deep);
    assert_eq!(outline(&found), ["ac"]);
    assert_eq!(losses(&found), ["depth"]);
}

fn again(found: &Found) -> (Found, Rtf) {
    let written = write(&found.clip).unwrap();
    let back = try_read(&written.bytes).unwrap();
    (back, written)
}

#[test]
fn written_rtf_reads_back_with_the_same_content() {
    let pixel = format!(r"{{\pict\picwgoal400\piccropr100\pichgoal200\pngblip {PIXEL}}}");
    let body = [
        LISTS,
        r"\pard\qj\sb20\sa40\sl300\slmult1\keepn\plain\f0\fs21 {\b0 a\{\}\\}{\i\cf2\highlight3\u8364 ?\u-10179 ?\u-8704 ?}{\sub b}\line ",
        r#"{\field{\*\fldinst HYPERLINK "https://a.example/\\\\x" \\l "p"}{\fldrslt l{\b i}nk}}"#,
        &pixel,
        r"c\par\pard\outlinelevel0\rtlpar\plain h\par",
        r"\pard\li720\fi-360\ls1\ilvl0 x\par\ilvl1 y\par\ilvl0 z\par\pard\li720\fi-360\ls2 w\par",
        ROWS,
    ]
    .concat();
    let first = read(&document(&body));
    assert_eq!(losses(&first), [""; 0]);
    let (second, written) = again(&first);
    let text = String::from_utf8(written.bytes).unwrap();
    assert!(text.is_ascii() && written.differences.is_empty());
    assert_eq!(losses(&second), [""; 0], "{text}");
    assert_eq!(content(&second), content(&first), "{text}");
}

#[test]
fn a_restarted_list_counts_from_its_new_number() {
    let mut first = read(&document(&[LISTS, r"\pard\ls1 a\par b\par c\par"].concat()));
    let ids = first.order.clone();
    let mut model = Model::default();
    let mut parts = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let new = model.insert(Object::Paragraph("a".into())).unwrap();
        let mut properties = first.model().paragraph_properties(*id).unwrap().clone();
        if index == 1 {
            properties.flow.numbering.as_mut().unwrap().restart = Some(9);
        }
        model.set_paragraph_properties(new, properties).unwrap();
        parts.push((new, None));
    }
    first.order = parts.iter().map(|(id, _)| *id).collect();
    first.clip = clip(model, &parts);
    assert_eq!(labels(&first), ["3.", "9.", "10."]);
    assert_eq!(labels(&again(&first).0), ["3.", "9.", "10."]);
}

#[test]
fn a_part_of_a_paragraph_has_no_end_of_its_own() {
    let found = read(&document(r"\pard ab{\b cd}ef\par gh\par"));
    let source = found.clip.source().clone();
    let part = |parts: &[(usize, Range<usize>)]| {
        let parts = parts.iter().map(|(index, bytes)| eoc_model::ClipPart {
            object: found.order[*index],
            bytes: Some(bytes.clone()),
        });
        let content = ClipContent::Body(parts.collect());
        let clip = eoc_model::Clip::new(source.clone(), content).unwrap();
        try_read(&write(&clip).unwrap().bytes).unwrap()
    };
    let one = part(&[(0, 1..3)]);
    assert_eq!(
        (outline(&one), bytes(&one)),
        (vec!["bc".into()], vec![Some(0..2)])
    );
    let two = part(&[(0, 5..6), (1, 0..1)]);
    assert_eq!(outline(&two), ["f", "g"]);
}

/// One list for each number format of Word, from a file that Word 16 saved.
#[test]
fn every_list_that_word_saved_has_its_number_format() {
    check_word_lists(
        &Found::from(
            super::read(include_bytes!("word-lists.rtf"))
                .unwrap()
                .unwrap(),
        ),
        "levelnfc",
    );
}

#[test]
fn marks_around_numbers_restarts_and_plain_lists_of_word_keep_their_labels() {
    check_word_chapters(&Found::from(
        super::read(include_bytes!("word-chapters.rtf"))
            .unwrap()
            .unwrap(),
    ));
}
