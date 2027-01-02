use super::reader::File;
use super::{cell, fonts, numbering, picture};
use eoc_export::show::{Master, Mode, Options, Output};
use eoc_export::{PdfOptions, PdfProperties};
use eoc_model::{
    BoxDesign, BoxParagraph, CellRange, CellValue, Chart, ChartKind, Document, Drawing, Model,
    Object, ObjectId, Placeholder, PlaceholderKind, Series, Shape, SlideId, SlideRect, SlideSize,
    Snapshot, Table, TableLayout,
};

const INCH: u64 = 914_400;

fn frame(x: u64, y: u64, w: u64, h: u64) -> SlideRect {
    SlideRect {
        left_emu: (x * INCH) as i64,
        top_emu: (y * INCH) as i64,
        width_emu: w * INCH,
        height_emu: h * INCH,
    }
}

fn shape(model: &mut Model, slide: SlideId, shape: Shape, at: SlideRect) -> ObjectId {
    let drawing = Drawing {
        left_emu: at.left_emu,
        top_emu: at.top_emu,
        width_emu: at.width_emu,
        height_emu: at.height_emu,
        shape,
    };
    model.insert_on_slide(slide, drawing).unwrap()
}

fn deck() -> (Snapshot, [SlideId; 2], [ObjectId; 2]) {
    let mut model = Model::default();
    let slides = [(); 2].map(|()| model.begin_slide().unwrap());
    model
        .set_slide_size(SlideSize {
            width_emu: 10 * INCH,
            height_emu: 8 * INCH,
        })
        .unwrap();
    model.set_document_language(Some("en".into())).unwrap();
    let [first, second] = slides;
    let title = shape(
        &mut model,
        first,
        Shape::TextBox("Plan".into()),
        frame(1, 0, 8, 1),
    );
    let mut design = BoxDesign {
        placeholder: Some(Placeholder {
            kind: PlaceholderKind::Title,
            index: None,
        }),
        ..BoxDesign::default()
    };
    model.set_box_design(title, design.clone()).unwrap();
    let list = shape(
        &mut model,
        first,
        Shape::TextBox("One\nTwo".into()),
        frame(1, 1, 8, 2),
    );
    design.placeholder = None;
    for index in 0..2 {
        let mut item = BoxParagraph::default();
        item.flow.numbering = Some(numbering("S", index as u8));
        item.level = Some(index as u8);
        design.paragraphs.insert(index, item);
    }
    model.set_box_design(list, design).unwrap();
    let image = shape(&mut model, first, picture(""), frame(1, 3, 2, 1));
    let mut grid = Table::new(2, 2).unwrap();
    grid.set(0, 0, cell("Head", 1, 2)).unwrap();
    grid.set(1, 0, cell("A", 1, 1)).unwrap();
    grid.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })
    .unwrap();
    model
        .insert_slide_structure(first, frame(1, 4, 4, 2), Object::Table(grid))
        .unwrap();
    let mut data = Table::new(2, 1).unwrap();
    for (row, value) in [(0, 2.), (1, 4.)] {
        data.set_value(row, 0, CellValue::Number(value)).unwrap();
    }
    let data = model.insert(Object::Table(data)).unwrap();
    let range = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let series = Series::new(String::new(), ChartKind::Column, range);
    model
        .insert_slide_structure(
            second,
            frame(1, 1, 6, 5),
            Object::Chart(Chart::new("Growth".into(), vec![series])),
        )
        .unwrap();
    let back = shape(
        &mut model,
        second,
        Shape::TextBox("Back".into()),
        frame(1, 6, 4, 1),
    );
    model.set_slide_link(back, Some(first)).unwrap();
    model.set_slide_notes(first, "Say it".into()).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    (snapshot, slides, [image, back])
}

#[test]
fn slides_expose_titles_lists_tables_figures_and_links_below_their_own_section() {
    let (snapshot, slides, [image, _]) = deck();
    let mut fonts = fonts();
    let output = Output::new(&snapshot, &slides, &mut fonts, &Options::default()).unwrap();
    let options = PdfOptions {
        properties: PdfProperties {
            title: Some("Deck".into()),
            ..PdfProperties::default()
        },
        language: None,
        ..PdfOptions::default()
    };
    let result = output.pdf_with(&options, &mut || false).unwrap();
    assert!(!result.report.missing_title && !result.report.missing_language);
    assert_eq!(result.report.missing_alternatives, [image]);
    let file = File::open(result.bytes);
    let lines = file.structure();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0],
        r#"Sect[H1["Plan"] L(Decimal)[LI[Lbl["1."] LBody[P["One"] L(LowerAlpha)[LI[Lbl["a)"] LBody[P["Two"]]]]]]] Figure[] Table[TR[TH(Column,columns=2)[P["Head"]]] TR[TD[P["A"]] TD[]]]]"#
    );
    assert!(lines[1].starts_with("Sect[Figure(alt=Growth)["));
    assert!(lines[1].contains(r#"P["Growth"]"#));
    assert!(lines[1].ends_with(r#"Link[P["Back"] @1]]"#));
    assert_eq!(file.bookmarks(), ["Plan 1", "2 2"]);
}

#[test]
fn notes_stay_in_the_section_of_their_slide_and_sheet_fields_are_artifacts() {
    let (snapshot, [first, _], _) = deck();
    let mut fonts = fonts();
    let options = Options {
        mode: Mode::Notes,
        master: Master {
            header: "Top".into(),
            footer: "End".into(),
            ..Master::default()
        },
        ..Options::default()
    };
    let output = Output::new(&snapshot, &[first], &mut fonts, &options).unwrap();
    let file = File::open(output.pdf(&mut || false).unwrap());
    let lines = file.structure();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with(r#"Sect[H1["Plan"]"#));
    assert!(lines[0].ends_with(r#"P["Say it"]]"#));
    assert_eq!(file.pages[0].artifacts, "TopEnd");
}
