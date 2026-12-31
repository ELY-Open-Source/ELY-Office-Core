//! Reads finished PDF and PNG files byte by byte, without any EOC reader.
use eoc::export::show::{Mode, Options, Order, Output};
use eoc::model::{
    CellValue, Chart, ChartKind, Comment, CommentTarget, Crop, CustomShow, Document, Drawing,
    MediaCaption, MediaKind, MediaSource, Model, Object, Picture, Scoreboard, Series, Shape,
    ShowAction, SlideId, SlideMedia, SlideObjectSettings, SlideRect, SlideSettings, SlideSize,
    Snapshot, Table, TransitionSound,
};
use eoc::render::picture_data;
use eoc_text::Fonts;

#[path = "range_support/pdf.rs"]
mod pdf_reader;
#[allow(dead_code)]
#[path = "range_support/scan.rs"]
mod scan;

const SHOWN: &str = "746186001";
const OTHER: &str = "746186002";
const HIDDEN: &str = "746186003";
const NOTES: &str = "746186004";
const OTHER_NOTES: &str = "746186005";
const REMARK: &str = "746186006";
const SOURCE: &str = "746186007.mp4";
const CAPTION: &str = "746186008";
const SCORE: &str = "746186009.xlsx";
const EXTRA: &str = "746186010";
const SHOW: &str = "746186011";
const SOUND: &str = "746186012.wav";
const SIZE: SlideSize = SlideSize {
    width_emu: 7_315_200,
    height_emu: 3_657_600,
};

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    fonts
}

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 914_400,
        top_emu: 914_400,
        width_emu: 3_657_600,
        height_emu: 914_400,
        shape,
    }
}

fn deck() -> (Model, [SlideId; 3]) {
    let mut model = Model::default();
    let ids = std::array::from_fn(|_| model.begin_slide().unwrap());
    model.set_slide_size(SIZE).unwrap();
    for (id, text) in ids.into_iter().zip([OTHER, SHOWN, OTHER]) {
        model
            .insert_on_slide(id, drawing(Shape::TextBox(text.into())))
            .unwrap();
        let notes = if text == SHOWN { NOTES } else { OTHER_NOTES };
        model.set_slide_notes(id, notes.into()).unwrap();
        model
            .record_comment(
                Comment {
                    target: CommentTarget::Slide {
                        slide: id,
                        x_emu: 0,
                        y_emu: 0,
                    },
                    author: "EOC".into(),
                    text: REMARK.into(),
                    created_unix_ms: 1_714_000_000_000,
                },
                Default::default(),
            )
            .unwrap();
    }
    let hidden = model
        .insert_on_slide(ids[1], drawing(Shape::TextBox(HIDDEN.into())))
        .unwrap();
    model
        .set_slide_object_settings(
            hidden,
            SlideObjectSettings {
                hidden: true,
                ..Default::default()
            },
        )
        .unwrap();
    model
        .set_slide_settings(
            ids[1],
            SlideSettings {
                score: Some(Scoreboard {
                    path: Some(SCORE.into()),
                    name: "1".into(),
                    sheet: "Sheet1".into(),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    model
        .set_custom_shows(vec![CustomShow {
            name: SHOW.into(),
            slides: vec![ids[0], ids[1]],
        }])
        .unwrap();
    for (id, action) in [(ids[1], true), (ids[2], false)] {
        let object = model.slide_layers(id).unwrap()[0].id;
        if action {
            let name = SHOW.into();
            model
                .set_show_action(
                    object,
                    Some(ShowAction::Custom {
                        name,
                        returns: true,
                    }),
                )
                .unwrap();
        } else {
            model.set_slide_link(object, Some(ids[0])).unwrap();
        }
        model
            .record_slide_sound(
                id,
                Some(TransitionSound::Play {
                    name: SOUND.into(),
                    source: MediaSource::local(SOUND.into()).unwrap(),
                    looped: true,
                }),
            )
            .unwrap();
    }
    (model, ids)
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn check_png(png: &[u8], private: &[&str]) {
    let mut rest = &png[8..];
    let mut tags = Vec::new();
    while !rest.is_empty() {
        let size = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        tags.push(std::str::from_utf8(&rest[4..8]).unwrap());
        rest = &rest[size + 12..];
    }
    tags.sort_unstable();
    tags.dedup();
    assert_eq!(tags, ["IDAT", "IEND", "IHDR", "pHYs", "sRGB"]);
    for value in private {
        assert_eq!(scan::find(png, value), None);
    }
}

fn export(snap: &Snapshot, pages: &[SlideId], options: &Options) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut fonts = fonts();
    let mut out = Output::new(snap, pages, &mut fonts, options).unwrap();
    let pdf = out.pdf(&mut || false).unwrap();
    let images = (0..out.pages().len())
        .map(|i| out.png(i, 48, [255; 4], &mut || false).unwrap())
        .collect();
    (pdf, images)
}

#[test]
fn slide_pages_print_the_selected_slide_and_nothing_stored_next_to_it() {
    let (model, [_, page, _]) = deck();
    let snap = snapshot(model);
    let private = [
        OTHER,
        HIDDEN,
        NOTES,
        OTHER_NOTES,
        REMARK,
        SCORE,
        SHOW,
        SOUND,
    ];
    let (pdf, images) = export(&snap, &[page], &Options::default());
    pdf_reader::check(&pdf, &[SHOWN], &private);
    assert_eq!(images.len(), 1);
    check_png(&images[0], &private);
    // The reader finds the same strings once they are part of the output.
    let (pdf, _) = export(&snap, snap.model().slides(), &Options::default());
    pdf_reader::check(&pdf, &[SHOWN, OTHER], &[]);
}

#[test]
fn the_picture_of_a_slide_does_not_change_with_its_unselected_neighbours() {
    let (model, [_, page, _]) = deck();
    let snap = snapshot(model);
    let mut single = Model::default();
    let only = single.begin_slide().unwrap();
    single.set_slide_size(SIZE).unwrap();
    single
        .insert_on_slide(only, drawing(Shape::TextBox(SHOWN.into())))
        .unwrap();
    let single = snapshot(single);
    assert_eq!(
        export(&snap, &[page], &Options::default()).1,
        export(&single, &[only], &Options::default()).1
    );
}

#[test]
fn posters_print_visible_pixels_without_the_movie_captions_or_its_path() {
    let (mut model, [_, page, _]) = deck();
    let left = [201, 17, 45, 255];
    let right = [13, 84, 215, 255];
    let mut media = SlideMedia::new(MediaKind::Video, MediaSource::local(SOURCE.into()).unwrap());
    media.captions.push(MediaCaption {
        language: "en-US".into(),
        webvtt: format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{CAPTION}\n")
            .into_bytes()
            .into(),
    });
    let poster = Picture {
        data: picture_data(scan::png(2, 1, &[left, right], EXTRA).into()).unwrap(),
        crop: Crop::new(50_000, 0, 0, 0).unwrap(),
        alt_text: String::new(),
    };
    model
        .insert_slide_media(page, drawing(Shape::Picture(poster)), media)
        .unwrap();
    let snap = snapshot(model);
    let (pdf, images) = export(&snap, &[page], &Options::default());
    let private = [SOURCE, CAPTION, "WEBVTT", EXTRA, OTHER];
    pdf_reader::check(&pdf, &[SHOWN], &private);
    let has = |data: &[u8], pixel: &[u8]| data.windows(3).any(|w| w == &pixel[..3]);
    assert!(has(&pdf, &right) && !has(&pdf, &left));
    check_png(&images[0], &private);
    let pixels = eoc::render::decode_image(&images[0], 0).unwrap().page.rgba;
    let shows = |pixel: [u8; 4]| pixels.as_chunks::<4>().0.contains(&pixel);
    assert!(shows(right) && !shows(left));
}

#[test]
fn notes_pages_print_only_the_notes_of_the_selected_slide() {
    let (model, [_, page, _]) = deck();
    let snap = snapshot(model);
    let options = Options {
        mode: Mode::Notes,
        ..Options::default()
    };
    let private = [OTHER, OTHER_NOTES, HIDDEN, REMARK, SCORE, SHOW, SOUND];
    let (pdf, images) = export(&snap, &[page], &options);
    pdf_reader::check(&pdf, &[SHOWN, NOTES], &private);
    for image in images {
        check_png(&image, &private);
    }
}

#[test]
fn handouts_leave_hidden_and_unselected_slides_out_of_every_slot() {
    let (mut model, [first, page, last]) = deck();
    model.set_slide_hidden(last, true).unwrap();
    let snap = snapshot(model);
    let options = Options {
        mode: Mode::Handouts {
            per_page: 4,
            order: Order::AcrossThenDown,
        },
        ..Options::default()
    };
    let private = [
        OTHER,
        NOTES,
        OTHER_NOTES,
        HIDDEN,
        REMARK,
        SCORE,
        SHOW,
        SOUND,
    ];
    let (pdf, images) = export(&snap, &[page, last], &options);
    pdf_reader::check(&pdf, &[SHOWN], &private);
    check_png(&images[0], &private);
    let (pdf, _) = export(&snap, &[first, page], &options);
    pdf_reader::check(&pdf, &[SHOWN, OTHER], &[OTHER_NOTES, NOTES]);
}

#[test]
fn a_chart_prints_its_series_but_not_the_rest_of_its_attached_workbook() {
    let (mut model, [_, page, _]) = deck();
    let mut data = Table::new(4, 4).unwrap();
    for (row, value) in [(0, 3.), (1, 5.)] {
        data.set_value(row, 0, CellValue::Number(value)).unwrap();
    }
    data.set_value(3, 3, CellValue::Text(EXTRA.into())).unwrap();
    let id = model
        .insert_on_slide(page, drawing(Shape::Rectangle))
        .and_then(|_| model.insert(Object::Table(data)))
        .unwrap();
    let values = eoc::model::CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let chart = Chart::new(
        String::new(),
        vec![Series::new(String::new(), ChartKind::Column, values)],
    );
    let last = *model.slides().last().unwrap();
    let frame = SlideRect {
        left_emu: 914_400,
        top_emu: 914_400,
        width_emu: 3_657_600,
        height_emu: 1_828_800,
    };
    model
        .insert_slide_structure(last, frame, Object::Chart(chart))
        .unwrap();
    let snap = snapshot(model);
    let (pdf, images) = export(&snap, &[last], &Options::default());
    pdf_reader::check(&pdf, &[OTHER], &[EXTRA, SHOWN]);
    check_png(&images[0], &[EXTRA]);
}
