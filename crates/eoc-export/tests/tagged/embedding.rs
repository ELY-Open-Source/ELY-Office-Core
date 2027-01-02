//! A font that forbids embedding is replaced and named. It never stops the whole file.
use std::convert::Infallible;

use super::{LATIN, change, fonts, options, paragraph, restricted, section, sheets};
use eoc_export::batch::{Cause, Content, File, Item, Outcome, Receipt, Signal, Sink, Target, run};
use eoc_export::image::PageError;
use eoc_export::{DocumentPdf, PageSelection, PdfOptions, show};
use eoc_model::{
    BannerItem, BannerRun, BannerStyle, Document, Drawing, Format, Model, Shape, SlideSize,
    Snapshot,
};
use eoc_table::format::Locale;
use eoc_text::{FontId, Fonts, OfficeApp, OfficeFonts};

#[derive(Default)]
struct Shelf {
    file: Vec<u8>,
}

impl Sink for Shelf {
    type Stream = Vec<u8>;
    type Error = Infallible;

    fn open(&mut self, _: File) -> Result<Vec<u8>, Infallible> {
        Ok(Vec::new())
    }

    fn close(&mut self, stream: Vec<u8>) -> Result<(), Infallible> {
        self.file = stream;
        Ok(())
    }

    fn commit(&mut self, _: usize) -> Result<(), Infallible> {
        Ok(())
    }

    fn discard(&mut self, _: usize) -> Result<(), Infallible> {
        self.file.clear();
        Ok(())
    }
}

/// The command line and hosts with many files write every kind of document this way.
fn export(
    snapshot: &Snapshot,
    fonts: &Fonts,
    content: Content,
) -> Result<(Vec<u8>, Receipt), PageError> {
    let mut shelf = Shelf::default();
    let mut item = Some(Item {
        snapshot: snapshot.clone(),
        fonts: fonts.fork(),
        content,
        selection: PageSelection::default(),
        target: Target::Pdf(PdfOptions::default()),
    });
    let mut outcomes = run(
        1,
        |_| Ok::<_, Infallible>(item.take().unwrap()),
        &mut shelf,
        &mut |_| Signal::Continue,
    );
    match outcomes.pop().unwrap() {
        Outcome::Written(receipt) => Ok((shelf.file, receipt)),
        Outcome::Failed {
            cause: Cause::Output(error),
            ..
        } => Err(error),
        _ => panic!("neither written nor refused by the output"),
    }
}

fn locked(fonts: &mut Fonts) -> FontId {
    fonts.add_embedded_as("Locked", restricted()).unwrap()[0]
}

/// The Latin test font without its restriction.
fn latin() -> FontId {
    Fonts::default().add_embedded(LATIN.into()).unwrap()[0]
}

/// One font was replaced: its identity, the name in the document, the new fonts and the pages.
fn replaced(receipt: &Receipt) -> (FontId, Vec<&str>, Vec<FontId>, &[u32]) {
    let [font] = &receipt.embedding.replaced[..] else {
        panic!("{:?}", receipt.embedding);
    };
    assert!(font.replacements.iter().all(|font| !font.names.is_empty()));
    (
        font.font,
        font.requested.iter().map(String::as_str).collect(),
        font.replacements.iter().map(|font| font.font).collect(),
        &font.pages,
    )
}

fn letter() -> Snapshot {
    let mut model = Model::default();
    let id = paragraph(&mut model, "many words that wrap at the edge");
    change(&mut model, id, |p| {
        p.section = Some(Box::new(section(3440, 4000)));
    });
    Document::new(model).unwrap().snapshot().unwrap()
}

#[test]
fn a_document_is_written_with_the_replacement_and_the_moved_breaks_in_its_report() {
    let snapshot = letter();
    let mut fonts = fonts();
    let id = locked(&mut fonts);
    let mut options = options();
    options.default_style.families.insert(0, "Locked".into());
    let content = Content::Document {
        options: options.clone(),
    };
    let (bytes, receipt) = export(&snapshot, &fonts, content).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert_eq!(
        replaced(&receipt),
        (id, vec!["Locked"], vec![latin()], &[1][..])
    );
    let report = &receipt.embedding;
    assert_eq!((report.original_pages, report.pages), (1, 1));
    assert_eq!(
        (&report.changed[..], &report.rebroken[..]),
        (&[1][..], &[1][..])
    );

    let faces = fonts.faces().count();
    let mut laid_out = Vec::new();
    let made = DocumentPdf::new(
        &snapshot,
        &mut fonts,
        &options,
        &PageSelection::default(),
        &PdfOptions::default(),
        &mut |pages| laid_out.push(pages),
        &mut || false,
    )
    .unwrap();
    assert_eq!((made.file.bytes, &made.pages[..]), (bytes, &[1][..]));
    assert_eq!(&made.embedding, report);
    assert_eq!(laid_out, [1, 1]);
    // A window that shows the document keeps the font.
    assert_eq!(fonts.faces().count(), faces);
}

#[test]
fn a_workbook_replaces_a_font_that_only_its_footer_uses() {
    let (state, ids) = sheets::book();
    let state = state
        .preview_edit(|tx| {
            let mut page = eoc_table::workbook::table(tx.model(), ids[0])?
                .print_settings()
                .clone();
            page.margins = [400_000; 4];
            page.paper = eoc_model::PrintPaper::A4;
            page.banners.odd.footer.sections[1].push(BannerRun {
                style: BannerStyle {
                    format: Format {
                        font_family: Some("Locked".into()),
                        ..Format::default()
                    },
                    ..BannerStyle::default()
                },
                item: BannerItem::Text("EOC".into()),
            });
            eoc_table::print::set_settings(tx, ids[0], page)
        })
        .unwrap();
    let mut fonts = fonts();
    let id = locked(&mut fonts);
    let content = Content::Workbook {
        sheets: ids[..1].to_vec(),
        locale: Locale::EnUs,
        context: sheets::CONTEXT,
        page_limit: 16,
        options: sheets::options(&["EOC-Latn", "EOC-Hans"]),
    };
    let (bytes, receipt) = export(&state, &fonts, content).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    // The cells use the replacement already, so only the request tells where it stands in.
    assert_eq!(
        replaced(&receipt),
        (id, vec!["Locked"], vec![latin()], &receipt.pages[..])
    );
}

fn deck(families: &[&str]) -> Snapshot {
    let mut model = Model::default();
    let slides: Vec<_> = (families.iter())
        .map(|_| model.begin_slide().unwrap())
        .collect();
    model
        .set_slide_size(SlideSize {
            width_emu: 9_144_000,
            height_emu: 6_858_000,
        })
        .unwrap();
    for (&family, slide) in families.iter().zip(slides) {
        let drawing = Drawing {
            left_emu: 914_400,
            top_emu: 914_400,
            width_emu: 5_486_400,
            height_emu: 914_400,
            shape: Shape::TextBox("Plan".into()),
        };
        let id = model.insert_on_slide(slide, drawing).unwrap();
        let format = Format {
            font_family: Some(family.into()),
            ..Format::default()
        };
        model.set_text_format(id, 0..4, format).unwrap();
    }
    Document::new(model).unwrap().snapshot().unwrap()
}

#[test]
fn a_deck_reports_only_the_slides_that_used_the_font() {
    let snapshot = deck(&["EOC-Latn", "Locked", "EOC-Latn"]);
    let mut fonts = fonts();
    let id = locked(&mut fonts);
    let content = Content::Slides {
        slides: snapshot.model().slides().to_vec(),
        options: show::Options::default(),
    };
    let (bytes, receipt) = export(&snapshot, &fonts, content).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert_eq!(receipt.pages, [1, 2, 3]);
    assert_eq!(
        replaced(&receipt),
        (id, vec!["Locked"], vec![latin()], &[2][..])
    );
    assert_eq!(receipt.embedding.pages, 3);

    let clean = deck(&["EOC-Latn"]);
    let content = Content::Slides {
        slides: clean.model().slides().to_vec(),
        options: show::Options::default(),
    };
    let (_, receipt) = export(&clean, &fonts, content).unwrap();
    assert!(receipt.embedding.replaced.is_empty() && receipt.embedding.changed.is_empty());
}

#[test]
fn a_character_that_no_other_font_has_is_an_error_and_not_a_silent_box() {
    let mut fonts = Fonts::default();
    let han = fonts.add_embedded(super::HAN.into()).unwrap()[0];
    assert!(!fonts.covers(han, 'm').unwrap());
    let id = locked(&mut fonts);
    let mut options = options();
    options.default_style.families.insert(0, "Locked".into());
    let error = export(&letter(), &fonts, Content::Document { options }).unwrap_err();
    assert!(
        matches!(&error, PageError::NoReplacement(fonts) if fonts[0].font == id),
        "{error:?}"
    );
}

#[test]
fn without_any_other_font_the_error_names_the_one_in_the_way() {
    let mut fonts = Fonts::default();
    let id = locked(&mut fonts);
    let content = Content::Document { options: options() };
    let error = export(&letter(), &fonts, content).unwrap_err();
    let PageError::NoReplacement(names) = error else {
        panic!("{error:?}");
    };
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].font, id);
    assert!(!names[0].names.is_empty());
}

/// The same font as another file, which a collection keeps apart.
fn copy(font: &[u8], mark: &str) -> std::sync::Arc<[u8]> {
    [font, mark.as_bytes()].concat().into()
}

/// A letter in the font "Locked", with the choice of fonts that Word makes.
fn as_in_word(fonts: &mut Fonts) -> Receipt {
    fonts.follow_office(OfficeFonts::new(OfficeApp::Word, []));
    let mut options = options();
    options.default_style.families = vec!["Locked".into()];
    let (bytes, receipt) = export(&letter(), fonts, Content::Document { options }).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    receipt
}

#[test]
fn the_replacement_is_the_one_that_word_takes_for_a_missing_font() {
    // Word takes Cambria. Either file can come first by its digest, so each has the name once.
    for (cambria, other) in [("a", "b"), ("b", "a")] {
        let mut fonts = Fonts::default();
        let id = locked(&mut fonts);
        let expected = fonts
            .add_embedded_as("Cambria", copy(LATIN, cambria))
            .unwrap()[0];
        fonts.add_embedded_as("Other", copy(LATIN, other)).unwrap();
        let receipt = as_in_word(&mut fonts);
        assert_eq!(
            replaced(&receipt),
            (id, vec!["Locked"], vec![expected], &[1][..])
        );
    }
}

#[test]
fn a_stand_in_that_forbids_embedding_too_is_passed_over() {
    let wide = |name: &str| -> Vec<u8> { name.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let mut data = restricted().to_vec();
    let (old, new) = (wide("EOC-Lock"), wide("EOC-Camb"));
    let at = data
        .windows(old.len())
        .position(|part| part == old)
        .unwrap();
    data[at..at + new.len()].copy_from_slice(&new);
    let mut fonts = Fonts::default();
    let id = locked(&mut fonts);
    fonts.add_embedded_as("Cambria", data.into()).unwrap();
    let free = fonts.add_embedded_as("Other", LATIN.into()).unwrap()[0];
    let receipt = as_in_word(&mut fonts);
    assert_eq!(
        replaced(&receipt),
        (id, vec!["Locked"], vec![free], &[1][..])
    );
}
