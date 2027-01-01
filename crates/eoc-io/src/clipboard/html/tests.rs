use eoc_model::{
    Alignment, LineSpacing, Marker, NumberFormat, Object, ReferenceKind, VerticalAlign,
};

use eoc_model::{CellRange, CellValue, Clip, ClipContent, Document, Model, ObjectId, Table};

use super::super::Html;
use super::super::tests::{
    Found, bytes, cells, check_word_chapters, check_word_lists, clip, content, labels, losses,
    outline,
};
use super::*;

fn try_read(source: &str, fragment: Option<Range<usize>>) -> Option<Found> {
    super::read(source, fragment, Culture::default())
        .unwrap()
        .map(Found::from)
}

fn read(source: &str) -> Found {
    try_read(source, None).unwrap()
}

const WORD: &str = r#"<html xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w="urn:schemas-microsoft-com:office:word">
<head><meta name=Generator content="Microsoft Word 15">
<!--[if gte mso 9]><xml><w:WordDocument></w:WordDocument></xml><![endif]-->
<style>
<!--
 /* Font Definitions */
 @font-face
	{font-family:"Cambria Math";}
 p.MsoNormal, li.MsoNormal, div.MsoNormal
	{margin-top:0cm;margin-bottom:8.0pt;line-height:107%;font-size:11.0pt;font-family:"Calibri",sans-serif;}
 @list l0
	{mso-list-id:1;}
-->
</style></head>
<body lang=EN-GB><!--StartFragment-->
<p class=MsoNormal align=center style='text-align:center'>One <b>two</b><span
style='color:red'> three</span><o:p></o:p></p>
<p class=MsoNormal><o:p>&nbsp;</o:p></p>
<p class=MsoListParagraph style='text-indent:-18.0pt;mso-list:l0 level1 lfo1'><![if !supportLists]><span
style='mso-list:Ignore'>1.<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;&nbsp; </span></span><![endif]>First</p>
<p class=MsoListParagraph style='mso-list:l0 level2 lfo1'><![if !supportLists]><span
style='mso-list:Ignore'>a)<span>&nbsp; </span></span><![endif]>Inner</p>
<p class=MsoListParagraph style='mso-list:l0 level1 lfo1'><![if !supportLists]><span
style='mso-list:Ignore'>2.<span>&nbsp; </span></span><![endif]>Second</p>
<!--EndFragment--></body></html>"#;

#[test]
fn word_paragraphs_keep_styles_empty_lines_and_numbering() {
    let found = read(WORD);
    assert_eq!(
        outline(&found),
        ["One two three", "", "First", "Inner", "Second"]
    );
    assert_eq!(losses(&found), [""; 0]);
    assert_eq!(labels(&found), ["1.", "a)", "2."]);
    let first = found.order[0];
    let runs = found.model().text_formats(first).unwrap();
    let texts: Vec<_> = runs.iter().map(|run| run.bytes.clone()).collect();
    assert_eq!(texts, [0..4, 4..7, 7..13]);
    assert_eq!(runs[1].format.bold, Some(true));
    assert_eq!(runs[2].format.color_rgb, Some([255, 0, 0]));
    assert!(
        runs.iter()
            .all(|run| run.format.font_family.as_deref() == Some("Calibri")
                && run.format.language.as_deref() == Some("EN-GB"))
    );
    let format = found.model().paragraph_format(first).unwrap();
    assert_eq!(format.alignment, Some(Alignment::Center));
    let flow = &found.model().paragraph_properties(first).unwrap().flow;
    assert_eq!(
        (flow.after, flow.line),
        (Some(160), Some(LineSpacing::Auto(257)))
    );
    // All paragraphs of one list must carry equal definitions, or they count apart.
    let numbering = |index: usize| {
        let id = found.order[index];
        found
            .model()
            .paragraph_properties(id)
            .unwrap()
            .flow
            .numbering
            .clone()
            .unwrap()
    };
    assert_eq!(numbering(2).levels, numbering(3).levels);
    assert_eq!(numbering(2).instance, numbering(4).instance);
    assert_eq!(
        numbering(3).levels[1].marker,
        Marker::Number(NumberFormat::LowerLetter)
    );
}

#[test]
fn browser_text_collapses_spaces_and_keeps_links_and_lists() {
    let found = read(
        "<meta charset='utf-8'><h2 style=\"font-size: 1.5em\">  Title\n</h2>text <a href=\"https://a.example/?x=1&amp;y=2\">a\n <i>link</i></a> \
         end<br><br>x<ol start=3 type=a><li>c<ul><li>in</ul><li value=7>g</ol><p>1<span class=\"Apple-converted-space\">&nbsp;</span>2</p>",
    );
    assert_eq!(
        outline(&found),
        ["Title", "text a link end\n\nx", "c", "in", "g", "1 2"]
    );
    assert_eq!(losses(&found), [""; 0]);
    assert_eq!(labels(&found), ["c.", "\u{25e6}", "g."]);
    let format = found.model().paragraph_format(found.order[0]).unwrap();
    assert_eq!(format.heading_level.map(|n| n.get()), Some(2));
    let links = &found
        .model()
        .paragraph_properties(found.order[1])
        .unwrap()
        .references;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].bytes, 5..11);
    let ReferenceKind::Hyperlink(target) = &links[0].kind else {
        panic!()
    };
    assert_eq!(target, "https://a.example/?x=1&y=2");
}

#[test]
fn wrappers_and_marks_of_web_programs_add_nothing() {
    let found = read(
        r#"<meta charset='utf-8'><b style="font-weight:normal;" id="docs-internal-guid-1"><p dir="ltr" style="line-height:1.38;margin-top:0pt"><span
        style="font-size:11pt;font-family:Arial,sans-serif;font-weight:700;white-space:pre-wrap;">Bold</span></p><ul style="margin-top:0"><li dir="ltr"
        style="list-style-type:disc" aria-level="1"><p dir="ltr" role="presentation"><span style="font-weight:400">Item</span></p></li></ul></b><br class="Apple-interchange-newline">"#,
    );
    assert_eq!(outline(&found), ["Bold", "Item"]);
    assert_eq!(losses(&found), [""; 0]);
    assert_eq!(bytes(&found), [None, None]);
    assert_eq!(labels(&found), ["\u{2022}"]);
    let bold = |index: usize| {
        let runs = found.model().text_formats(found.order[index]).unwrap();
        runs[0].format.bold
    };
    assert_eq!((bold(0), bold(1)), (Some(true), Some(false)));
}

#[test]
fn tables_keep_spans_nested_tables_and_text_outside_the_cells() {
    let found = read(
        "<table><caption>C</caption><tr><th rowspan=2 bgcolor=#ff0000>a<td colspan=2 valign=middle><p>b</p><p>c</p>\
         <tr>stray<td>d<td><table><tr><td>n</table>e</table>after",
    );
    assert_eq!(
        outline(&found),
        [
            "C",
            "stray",
            "[0,0+2x1=a|0,1+1x2=b\nc|1,1+1x1=d|1,2+1x1=e]",
            "after"
        ]
    );
    let Object::Table(table) = found.model().object(found.order[2]).unwrap() else {
        panic!()
    };
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.cells[&(0, 0)].fill, Some([255, 0, 0]));
    assert_eq!(layout.cells[&(0, 0)].format.bold, Some(true));
    assert_eq!(layout.cells[&(0, 1)].vertical, VerticalAlign::Center);
    let (at, nested) = &layout.cells[&(1, 2)].nested[0];
    assert_eq!((*at, nested.cell(0, 0).unwrap().text.as_str()), (0, "n"));
}

#[test]
fn only_the_fragment_is_read_and_its_context_gives_formats() {
    let source = "<html><body>no<table><tr><td><b>no<!--StartFragment-->yes<!--EndFragment-->no</b></td></tr></table></body></html>";
    let found = read(source);
    assert_eq!(outline(&found), ["yes"]);
    let runs = found.model().text_formats(found.order[0]).unwrap();
    assert_eq!(runs[0].format.bold, Some(true));
    let start = source.find("yes").unwrap();
    #[expect(clippy::reversed_empty_ranges)]
    for range in [start..start + 3, start..9999, 3..1] {
        let found = try_read(source, Some(range)).unwrap();
        assert_eq!(outline(&found), ["yes"]);
    }
    // Rows whose table stands outside of the fragment, as Excel writes them.
    let found = read("<table><!--StartFragment--><tr><td>1<td>2</tr><!--EndFragment--></table>");
    assert_eq!(outline(&found), ["[0,0+1x1=1|0,1+1x1=2]"]);
}

const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

#[test]
fn pictures_come_from_the_fragment_alone_and_nothing_else_is_opened() {
    let found = read(&format!(
        "<p>a<img alt=dot width=10 height=20 src='data:image/png;base64,{PIXEL}'>b<img src='file:///C:/x.png'>\
         <img src='https://a.example/x.png'><img src='data:image/png;base64,AAAA'></p>"
    ));
    assert_eq!(outline(&found), ["ab", "<dot>"]);
    assert_eq!(losses(&found), ["img", "img", "img"]);
    let Object::Drawing(drawing) = found.model().object(found.order[1]).unwrap() else {
        panic!()
    };
    assert_eq!((drawing.width_emu, drawing.height_emu), (95_250, 190_500));
    assert_eq!(
        found.model().picture_anchor(found.order[1]).unwrap(),
        Some((found.order[0], 1))
    );
}

#[test]
fn scripts_hidden_text_and_unsafe_links_never_reach_the_document() {
    let found = read(
        "<script>alert(1)</script><p onclick='x()'>a<span style='display:none'>h<b>h</b></span><a href='javascript:x()'>b</a>\
         <a href='file:///c:/x'>c</a><a href='//a.example'>d</a></p><iframe src=x>i</iframe><u>e</u>",
    );
    assert_eq!(outline(&found), ["abcd", "e"]);
    assert_eq!(losses(&found), ["a.href", "a.href", "a.href", "underline"]);
    for id in &found.order {
        assert!(
            found
                .model()
                .paragraph_properties(*id)
                .unwrap()
                .references
                .is_empty()
        );
    }
}

#[test]
fn broken_markup_keeps_its_text_and_deep_nesting_ends() {
    for (source, expected) in [
        ("<p>a<p>b</div></p></b>c", &["a", "b", "c"][..]),
        ("</td></table>x<td>y", &["x", "[0,0+1x1=y]"]),
        ("<b><p>x</b>y</p>", &["xy"]),
        ("a<b", &["a<b"]),
        (
            "<table><td rowspan=0 colspan=0>a<tr><td>b",
            &["[0,0+2x1=a|1,1+1x1=b]"],
        ),
        ("<pre>a\n  b\n</pre>", &["a\n  b"]),
        ("<p></p><p> </p><p><br></p>", &[""]),
    ] {
        assert_eq!(outline(&read(source)), expected, "{source}");
    }
    for nothing in ["", "<p></p> ", "<table></table>", "<style>p{}</style>"] {
        assert!(try_read(nothing, None).is_none(), "{nothing}");
    }
    let deep = format!("{}x{}y", "<div>".repeat(5000), "</div>".repeat(5000));
    let found = read(&deep);
    assert_eq!(outline(&found), ["x", "y"]);
    assert_eq!(losses(&found), ["depth"]);
    let tables = read(&format!("{}x", "<table><tr><td>".repeat(40)));
    assert_eq!(losses(&tables).len(), 24);
}

fn again(found: &Found) -> (Found, Html) {
    let written = write(&found.clip).unwrap();
    let back = try_read(&written.text, Some(written.fragment.clone())).unwrap();
    (back, written)
}

#[test]
fn written_fragments_read_back_with_the_same_content() {
    let source = format!(
        "<p style='margin:0 1pt 6pt 12pt;text-indent:-5pt;line-height:150%;text-align:right'>a<span style='mso-spacerun:yes'>&nbsp;&nbsp; </span>&nbsp;<b>b</b> &lt;c&gt; &amp;amp; \"q\" \
         <a href='https://a.example/?x=&quot;1&quot;&amp;y'>l<i>i</i>nk</a><sup>2</sup><br>new<span style=\"font-family:'O\\'N &amp; \\22 x'\">f</span></p>\
         <h3 style='margin:0'>H</h3><p style='margin:0'><br></p>\
         <ol type=A start=4><li style='margin:0'>x<ul><li style='margin:0'>y</ul><li value=9 style='margin:0'>z</ol>\
         <p style='margin:0'>p<img alt='&quot;&lt;' width=3 height=4 src='data:image/png;base64,{PIXEL}'>q</p>\
         <table><tr><td rowspan=2 style='border:1pt solid red;background:#010203;vertical-align:middle'>1<td style='font-weight:bold'><p>2<p>3\
         <tr><td style='vertical-align:bottom'>4<table><tr><td>n</table></table>"
    );
    let first = read(&source);
    assert_eq!(losses(&first), [""; 0]);
    let (second, written) = again(&first);
    assert!(written.differences.is_empty());
    assert_eq!(losses(&second), [""; 0], "{}", written.text);
    assert_eq!(content(&second), content(&first), "{}", written.text);
    // The offsets mark the same place as the comments.
    assert!(written.text[..written.fragment.start].ends_with("<!--StartFragment-->"));
    assert!(written.text[written.fragment.end..].starts_with("<!--EndFragment-->"));
    let (word, _) = again(&read(WORD));
    assert_eq!(content(&word)[..5], content(&read(WORD))[..5]);
}

#[test]
fn document_text_cannot_become_markup() {
    let mut model = Model::default();
    let hostile = "<script>x</script>--><!--EndFragment-->\"' &lt;\u{1}";
    let id = model.insert(Object::Paragraph(hostile.into())).unwrap();
    let written = write(&clip(model, &[(id, None)])).unwrap();
    let fragment = &written.text[written.fragment.clone()];
    assert!(!fragment.contains("<script") && !fragment.contains("<!--"));
    let back = read(&written.text);
    assert_eq!(outline(&back), [hostile.replace('\u{1}', "")]);
}

#[test]
fn text_without_a_block_continues_the_paragraph_around_it() {
    assert_eq!(bytes(&read("a<b>b</b>")), [Some(0..2)]);
    assert_eq!(bytes(&read("<p>a</p>")), [None]);
    assert_eq!(bytes(&read("a<p>b</p>c")), [Some(0..1), None, Some(0..1)]);
    assert_eq!(bytes(&read("<p>a</p>b<p>c</p>")), [None, None, None]);
    // The paragraph around the fragment gives its format and is not a part of it.
    let inner = read("<p class=MsoNormal><!--StartFragment--><b>a</b><!--EndFragment--></p>");
    assert_eq!(bytes(&inner), [Some(0..1)]);

    let found = read("<p>ab<b>cd</b><a href='https://a.example'>ef</a></p><p>gh</p>");
    let [first, second] = found.order[..] else {
        panic!()
    };
    let source = found.clip.source().clone();
    let part = |parts: &[(ObjectId, Option<Range<usize>>)]| {
        let parts = parts.iter().map(|(object, bytes)| eoc_model::ClipPart {
            object: *object,
            bytes: bytes.clone(),
        });
        let clip = Clip::new(source.clone(), ClipContent::Body(parts.collect())).unwrap();
        let html = write(&clip).unwrap();
        html.text[html.fragment].to_owned()
    };
    assert_eq!(
        part(&[(first, Some(3..5))]),
        "<span style=\"font-weight:bold;\">d</span><a href=\"https://a.example\">e</a>"
    );
    // A selection over the end of a paragraph has to keep the paragraphs apart.
    let both = read(&part(&[(first, Some(5..6)), (second, Some(0..1))]));
    assert_eq!(outline(&both), ["f", "g"]);
}

const EXCEL: &str = r##"<html xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"
xmlns:x="urn:schemas-microsoft-com:office:excel" xmlns="http://www.w3.org/TR/REC-html40">
<head><meta http-equiv=Content-Type content="text/html; charset=utf-8">
<meta name=ProgId content=Excel.Sheet><meta name=Generator content="Microsoft Excel 15">
<style>
<!--table
	{mso-displayed-decimal-separator:"\,";
	mso-displayed-thousand-separator:"\.";}
td
	{padding-top:1px;color:black;font-size:11.0pt;font-family:Calibri, sans-serif;mso-number-format:General;
	text-align:general;vertical-align:bottom;white-space:nowrap;mso-rotate:0;}
.xl65
	{mso-number-format:"\#\,\#\#0\.00\;\[Red\]\0022-\0022\#\,\#\#0\.00";}
.xl66
	{mso-number-format:"Short Date";border:.5pt solid windowtext;background:#FFFF00;mso-pattern:black none;}
.xl67
	{mso-number-format:"\@";text-align:center;white-space:normal;}
-->
</style></head>
<body link="#0563C1" vlink="#954F72">
<table border=0 cellpadding=0 cellspacing=0 width=192 style='border-collapse:collapse;width:144pt'>
<!--StartFragment-->
 <col width=64 span=3 style='width:48pt'>
 <tr height=20 style='height:15.0pt'>
  <td height=20 class=xl65 align=right width=64 style='height:15.0pt;width:48pt'>1.234,50</td>
  <td class=xl66 align=right width=64 style='border-left:none;width:48pt'>12/31/2026</td>
  <td class=xl67 width=64 style='width:48pt'>0012</td>
 </tr>
 <tr height=20 style='height:15.0pt'>
  <td height=20 colspan=3 style='height:15.0pt;mso-ignore:colspan'>A long text<br>
    runs over</td>
 </tr>
 <tr height=20>
  <td colspan=2 rowspan=2 align=right>-5,5</td><td>=1+1</td>
 </tr>
 <tr height=20><td align=center>TRUE</td></tr>
 <tr height=20><td>0042</td><td align=center>#DIV/0!</td><td>1.234</td></tr>
<!--EndFragment-->
</table></body></html>"##;

#[test]
fn excel_tables_become_cells_with_values_formats_and_looks() {
    let found = read(EXCEL);
    assert_eq!(
        cells(&found),
        [
            r##"0,0+1x1 1234.5 #,##0.00;[Red]"-"#,##0.00"##,
            "0,1+1x1 46387 m/d/yyyy",
            "0,2+1x1 \"0012\" @",
            "1,0+1x1 \"A long text\\nruns over\"",
            "2,0+2x2 -5.5",
            "2,2+1x1 \"=1+1\"",
            "3,2+1x1 Boolean(true)",
            "4,0+1x1 \"0042\"",
            "4,1+1x1 Error(\"#DIV/0!\")",
            "4,2+1x1 \"1.234\"",
        ]
    );
    assert_eq!(losses(&found), ["cell.value"]);
    let Object::Table(table) = found.model().object(found.order[0]).unwrap() else {
        panic!()
    };
    let grid = table.grid().unwrap();
    let look = |row, column| grid.look(row, column).cloned().unwrap_or_default();
    assert_eq!(look(0, 0), eoc_model::CellLook::default());
    assert_eq!(
        look(0, 1).fill,
        Some(eoc_model::CellFill::Solid([255, 255, 0]))
    );
    assert_eq!(look(0, 1).borders.top.unwrap().width_emu, 6350);
    assert_eq!(look(0, 1).borders.left, None);
    assert_eq!(
        look(0, 2).alignment.horizontal,
        eoc_model::CellHorizontal::Center
    );
    assert!(grid.is_wrapped(0, 2) && grid.is_wrapped(1, 0) && !grid.is_wrapped(0, 0));
    let style = table.cell(0, 0).unwrap().style.unwrap();
    let format = found.model().resolve_style(style).unwrap();
    assert_eq!(format.font_family.as_deref(), Some("Calibri"));
}

#[test]
fn stated_values_of_calc_sheets_and_old_excel_win_over_the_shown_text() {
    let calc = read(
        r#"<table><tr><td sdval="0.125" sdnum="1033;0;0%">13%</td><td sdval="1" sdnum="1033;0;BOOLEAN">TRUE</td>
        <td sdnum="1033;0;@">007</td></tr></table>"#,
    );
    assert_eq!(
        cells(&calc),
        [
            "0,0+1x1 0.125 0%",
            "0,1+1x1 Boolean(true)",
            "0,2+1x1 \"007\" @"
        ]
    );
    assert_eq!(losses(&calc), [""; 0]);
    let sheets = read(
        r#"<google-sheets-html-origin><table data-sheets-root="1"><tr>
        <td data-sheets-value="{&quot;1&quot;:3,&quot;3&quot;:46387.5}" data-sheets-numberformat="{&quot;1&quot;:5,&quot;2&quot;:&quot;yyyy-mm-dd&quot;,&quot;3&quot;:1}">2026-12-31</td>
        <td data-sheets-value="{&quot;1&quot;:2,&quot;2&quot;:&quot;12&quot;}">12</td>
        <td data-sheets-value="{&quot;1&quot;:4,&quot;4&quot;:1}" data-sheets-formula="=R[0]C[-1]=12">TRUE</td>
        <td data-sheets-value="[[[">3</td></tr></table></google-sheets-html-origin>"#,
    );
    assert_eq!(
        cells(&sheets),
        [
            "0,0+1x1 46387.5 yyyy-mm-dd",
            "0,1+1x1 \"12\"",
            "0,2+1x1 Boolean(true)",
            "0,3+1x1 3"
        ]
    );
    assert_eq!(losses(&sheets), ["cell.formula"]);
    let old = read(
        r#"<html xmlns:x="urn:schemas-microsoft-com:office:excel"><table><tr><td x:num="1.5">2</td><td x:str>1</td>
        <td x:err>#N/A</td><td x:num="1e999">4</td><td style='mso-number-format:"\[bad"'>5</td></tr></table>"#,
    );
    assert_eq!(
        cells(&old),
        [
            "0,0+1x1 1.5",
            "0,1+1x1 \"1\"",
            "0,2+1x1 Error(\"#N/A\")",
            "0,3+1x1 4",
            "0,4+1x1 5"
        ]
    );
    assert_eq!(losses(&old), ["cell.number-format"]);
}

#[test]
fn a_spreadsheet_table_beside_other_content_stays_a_table_of_the_text() {
    let mark = "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\">";
    for (source, expected) in [
        ("<table><tr><td>1</table><p>a", ["[0,0+1x1=1]", "a"]),
        ("<p>a</p><table><tr><td>1</table>", ["a", "[0,0+1x1=1]"]),
        (
            "<table><tr><td>1</table><table><tr><td>2</table>",
            ["[0,0+1x1=1]", "[0,0+1x1=2]"],
        ),
    ] {
        assert_eq!(outline(&read(&format!("{mark}{source}"))), expected);
    }
}

#[test]
fn written_cells_read_back_with_their_values() {
    let found = read(EXCEL);
    let (back, html) = again(&found);
    assert_eq!(cells(&back), cells(&found), "{}", html.text);
    assert!(html.differences.is_empty() && back.losses.is_empty());
    assert!(html.text.contains(">1,234.50</td>"), "{}", html.text);
    let Object::Table(table) = found.model().object(found.order[0]).unwrap() else {
        panic!()
    };
    let Object::Table(again) = back.model().object(back.order[0]).unwrap() else {
        panic!()
    };
    for (row, column) in [(0, 0), (0, 1), (0, 2), (2, 0)] {
        let look = |table: &Table| table.grid().unwrap().look(row, column).cloned();
        assert_eq!(look(again), look(table), "{row},{column}");
    }
}

#[test]
fn formulas_of_whole_columns_are_written_as_their_results() {
    let mut table = Table::new(1_048_576, 16_384).unwrap();
    table.set_value(0, 0, CellValue::Number(2.)).unwrap();
    table
        .set_value(1, 0, CellValue::Formula("=A1*2".into()))
        .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(table)).unwrap();
    let sheet = eoc_model::Worksheet {
        name: "S".into(),
        visibility: eoc_model::SheetVisibility::Visible,
        protection: eoc_model::SheetProtection::None,
    };
    model.set_sheet(id, sheet).unwrap();
    let range = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 1_048_576,
        column_count: 3,
    };
    let source = Document::new(model).unwrap().snapshot().unwrap();
    let html = write(&Clip::new(source, ClipContent::Cells(range)).unwrap()).unwrap();
    assert_eq!(html.text.matches("<td").count(), 2);
    assert_eq!(html.differences.len(), 1);
}

#[test]
fn a_range_that_excel_published_becomes_its_cells() {
    let found = read(include_str!("excel.html"));
    let filled: Vec<_> = cells(&found)
        .into_iter()
        .filter(|cell| cell.contains(' '))
        .collect();
    assert_eq!(
        filled,
        [
            r##"0,0+1x1 1234.57 #,##0.00;[Red]"-"#,##0.00"##,
            "0,1+1x1 \"########\" m/d/yyyy h:mm",
            "0,2+1x1 \"########\" m/d/yyyy",
            "0,3+1x1 \"0042\"",
            "0,4+1x1 \"007\" @",
            "0,5+1x1 0.26 0%",
            "1,0+1x3 \"A long text that runs over the next cells\"",
            "1,3+1x1 Boolean(true)",
            "1,4+1x1 Error(\"#DIV/0!\")",
            "1,5+1x1 2469.136",
            "2,0+2x2 \"merged\"",
            "2,2+1x1 \"two\\nlines\"",
            "2,3+1x1 \"########\" _-* #,##0.00\\ [$€-407]_-;\\-* #,##0.00\\ [$€-407]_-;_-* \"-\"??\\ [$€-407]_-;_-@_-",
            "2,4+1x1 \"  two  spaces \"",
            "2,5+1x1 \"=text\" @",
            "3,2+1x1 0.5 #\\ ?/?",
            "3,3+1x1 \"1e20\"",
            "3,4+1x1 123000000000",
            "3,5+1x1 -5",
            "4,0+1x1 \"part\"",
            "4,1+1x1 \"link\"",
            "4,2+1x1 12",
            "5,0+1x1 \"hidden\"",
            "6,0+1x1 \"end\"",
        ]
    );
    assert_eq!(
        losses(&found),
        [
            "underline",
            "underline",
            "row.hidden",
            "cell.covered",
            "cell.covered",
            "cell.covered",
            "cell.format",
            "cell.link",
            "cell.value"
        ]
    );
    let Object::Table(table) = found.model().object(found.order[0]).unwrap() else {
        panic!()
    };
    let look = |row, column| {
        table
            .grid()
            .unwrap()
            .look(row, column)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(look(0, 3), eoc_model::CellLook::default());
    assert_eq!(look(4, 2).alignment.rotation, 45);
    assert_eq!(
        look(4, 2).borders.bottom.unwrap().style,
        eoc_model::LineStyle::Double
    );
    assert_eq!(
        look(2, 0).alignment.vertical,
        eoc_model::CellVertical::Center
    );
}

/// From documents that Word 16 saved.
const SAVED: &str = r#"<html xmlns:w="urn:schemas-microsoft-com:office:word"><body lang=EN-US style='tab-interval:.5in'>
<div class=WordSection1>
<ol style='margin-top:0in' start=3 type=1>
 <li class=MsoNormal style='margin-bottom:0in;line-height:normal;mso-list:l0 level1 lfo1'><span style='mso-font-kerning:
     0pt'><span style='mso-spacerun:yes'> </span>a<o:p></o:p></span></li>
</ol>
<p class=MsoNormal style='margin-left:1.0in;text-indent:-.25in;
mso-list:l0 level2 lfo1'><![if !supportLists]><span
style='mso-font-kerning:0pt'><span style='mso-list:Ignore'>(3.a<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp;
</span></span></span><![endif]><span>b<o:p></o:p></span></p>
<ol style='margin-top:0in' start=4 type=1>
 <li class=MsoNormal style='margin-bottom:0in;mso-list:l0 level1 lfo1'><span>c<o:p></o:p></span></li>
</ol>
<ul style='margin-top:0in' type=disc><li class=MsoNormal style='mso-list:l1 level1 lfo2'>d</li></ul>
<ol style='margin-top:0in' start=5 type=1><li class=MsoNormal style='mso-list:l0 level1 lfo1'>e</li></ol>
<p class=MsoNormal dir=RTL style='text-align:right;mso-outline-level:1;direction:rtl;unicode-bidi:embed'><span dir=LTR>h<o:p></o:p></span></p>
<table class=MsoNormalTable border=0 cellspacing=0 cellpadding=0 style='border-collapse:collapse'>
 <thead>
  <tr style='mso-yfti-irow:0;mso-yfti-firstrow:yes;height:20.0pt'>
   <td width=74 style='width:55.4pt;border:none;border-top:solid black 1.0pt;
   mso-border-top-alt:solid black .5pt;background:yellow;padding:0in 0in 0in 0in'>
   <p class=MsoNormal align=right style='text-align:right'><span>x<o:p></o:p></span></p>
   </td>
   <td width=67 valign=top style='width:50.0pt'><p class=MsoNormal>y</p></td>
  </tr>
 </thead>
 <tr style='mso-yfti-irow:1;mso-yfti-lastrow:yes'><td colspan=2>z</td></tr>
</table>
</div></body></html>"#;

#[test]
fn lists_and_tables_that_word_saved_keep_their_numbers_and_sides() {
    let found = read(SAVED);
    assert_eq!(
        outline(&found),
        [
            " a",
            "b",
            "c",
            "d",
            "e",
            "h",
            "[0,0+1x1=x|0,1+1x1=y|1,0+1x2=z]"
        ]
    );
    assert_eq!(losses(&found), [""; 0]);
    assert_eq!(labels(&found), ["3.", "(3.a", "4.", "\u{2022}", "5."]);
    let model = found.model();
    let format = model.paragraph_format(found.order[5]).unwrap();
    assert_eq!(format.alignment, Some(Alignment::Start));
    assert_eq!(format.heading_level.map(|level| level.get()), Some(1));
    let Object::Table(table) = model.object(found.order[6]).unwrap() else {
        panic!()
    };
    let layout = table.document_layout().unwrap();
    assert_eq!((layout.header_rows, layout.rows[&0].height), (1, Some(400)));
    assert_eq!(layout.widths, [1108, 1000]);
    let first = &layout.cells[&(0, 0)];
    assert_eq!(first.vertical, VerticalAlign::Center);
    assert_eq!(first.horizontal, Some(Alignment::End));
    assert_eq!(first.borders[0].unwrap().width_eighth_pt, 4);
    assert_eq!(layout.cells[&(0, 1)].vertical, VerticalAlign::Top);
}

/// One list for each number format of Word, from a file that Word 16 saved.
#[test]
fn every_list_that_word_saved_has_its_number_format() {
    check_word_lists(
        &read(include_str!("word-lists.html")),
        "mso-level-number-format",
    );
}

#[test]
fn marks_around_numbers_restarts_and_plain_lists_of_word_keep_their_labels() {
    check_word_chapters(&read(include_str!("word-chapters.html")));
}
