//! What a new edit may not put into a document, because the writer of its format refuses it. Each
//! rule asks the writer where that has a function for the value.
use eoc_model::{
    Alignment, CellValue, Drawing, Format, FormatLoss, FormatProperty, FormatRule, Model,
    NewContent, Segment, Shape, SheetVisibility, ShowKind, ShowPages, Underline,
};

use crate::{Conformance, FileFormat, Input, OdfVersion, held, odf, slides, word};

/// The rule for a document that is saved in the format it was opened in. Others are converted.
pub(crate) fn rule(input: Input) -> Option<FormatRule> {
    let (Input::Document(format) | Input::Template(format)) = input else {
        return None;
    };
    Some(match format {
        FileFormat::Docx(_) => docx,
        FileFormat::Odt(OdfVersion::V1_4Extended) => odt_extended,
        FileFormat::Odt(_) => odt,
        FileFormat::Xlsx(_) => xlsx,
        FileFormat::Ods(OdfVersion::V1_2) => ods_1_2,
        FileFormat::Ods(OdfVersion::V1_3) => ods_1_3,
        FileFormat::Ods(_) => ods,
        FileFormat::Pptx(_) => pptx,
        FileFormat::Odp(OdfVersion::V1_4Extended) => odp_extended,
        FileFormat::Odp(OdfVersion::V1_2 | OdfVersion::V1_3) => odp_1_3,
        FileFormat::Odp(_) => odp,
    })
}

/// Names the property without which the writer takes the format.
fn text(format: &Format, writes: impl Fn(&Format) -> bool) -> Option<FormatLoss> {
    if writes(format) {
        return None;
    }
    let mut rest = format.clone();
    for &property in FormatProperty::ALL {
        if rest.clear(property) && writes(&rest) {
            return Some(FormatLoss::Text(property));
        }
    }
    if rest.script.take().is_some() && writes(&rest) {
        return Some(FormatLoss::Script);
    }
    if rest.font_size_hundredths_pt.take().is_some() && writes(&rest) {
        return Some(FormatLoss::FontSize);
    }
    Some(FormatLoss::FontName)
}

/// Writers leave it out without a word, because a conversion may carry it along. An edit asks for it.
fn second_language(format: &Format) -> bool {
    format.alt_language.is_some()
}

/// ODF has no lines that span a whole cell, and the writer makes plain ones of them.
fn accounting(format: &Format) -> bool {
    matches!(
        format.underline,
        Some(Underline::Accounting | Underline::DoubleAccounting)
    )
}

fn picture(drawing: &Drawing) -> bool {
    matches!(drawing.shape, Shape::Picture(_))
}

fn straight(drawing: &Drawing) -> bool {
    match &drawing.shape {
        Shape::Path(path) => {
            !path.even_odd
                && matches!(path.segments[..], [Segment::Move(from), Segment::Line(to)] if from != to)
        }
        _ => true,
    }
}

fn lost(loss: FormatLoss, when: bool) -> Option<FormatLoss> {
    when.then_some(loss)
}

fn docx(_: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Text(format) => text(format, |format| {
            word::writes(format) && !second_language(format)
        }),
        NewContent::Paragraph(format) => {
            let deep = format.heading_level.is_some_and(|level| level.get() > 9);
            lost(FormatLoss::HeadingLevel, deep)
        }
        NewContent::PlainStyle => Some(FormatLoss::Style),
        NewContent::Drawing(drawing, _) => lost(FormatLoss::Drawing, !picture(drawing)),
        _ => None,
    }
}

fn odt(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    plain_remarks(content).or_else(|| odt_extended(model, content))
}

/// Only the extended form of ODF 1.4 has answers to comments.
fn plain_remarks(content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Reply => Some(FormatLoss::Reply),
        NewContent::Resolved => Some(FormatLoss::Resolved),
        _ => None,
    }
}

fn odt_extended(_: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Text(format) => text(format, |format| {
            odf::writes_text(format) && !second_language(format) && !accounting(format)
        }),
        NewContent::Paragraph(format) => lost(
            FormatLoss::Alignment,
            format.alignment == Some(Alignment::Distribute),
        ),
        NewContent::Mark(format) => lost(FormatLoss::ParagraphMark, *format != Format::default()),
        NewContent::CellHeading => Some(FormatLoss::HeadingLevel),
        NewContent::CellWidth => Some(FormatLoss::CellWidth),
        NewContent::PlainStyle => Some(FormatLoss::Style),
        NewContent::Drawing(drawing, _) => lost(FormatLoss::Drawing, !picture(drawing)),
        _ => None,
    }
}

fn xlsx(_: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    lost(FormatLoss::Style, matches!(content, NewContent::PlainStyle))
}

fn ods(_: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    workbook(content, true)
}

/// Errors that are entered came with ODF 1.4.
fn ods_1_3(_: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Value(CellValue::Error(_)) => Some(FormatLoss::ErrorValue),
        _ => workbook(content, true),
    }
}

fn ods_1_2(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    ods_1_3(model, content).or_else(|| workbook(content, false))
}

fn workbook(content: NewContent<'_>, since_13: bool) -> Option<FormatLoss> {
    match content {
        NewContent::PlainStyle => Some(FormatLoss::Style),
        NewContent::Visibility(visibility) => lost(
            FormatLoss::VeryHidden,
            visibility == SheetVisibility::VeryHidden,
        ),
        NewContent::NumberFormat(code) => lost(
            FormatLoss::NumberFormat,
            !odf::writes_number(code, since_13),
        ),
        _ => None,
    }
}

fn pptx(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        // The writer leaves out what it has no form for, so the list of the format is asked too.
        NewContent::Text(format) => text(format, |format| {
            let target = FileFormat::Pptx(Conformance::Transitional);
            slides::writes(format) && !held::refuses(format, target)
        }),
        NewContent::PlainStyle => Some(FormatLoss::Style),
        NewContent::Drawing(drawing, _) => lost(FormatLoss::Path, !straight(drawing)),
        NewContent::Show(setup) => lost(FormatLoss::ShowPause, setup.pause_ms != 0),
        NewContent::Slides(setup) => {
            if !(0..=9999).contains(&setup.first_number) {
                return Some(FormatLoss::FirstNumber);
            }
            let old = model.slide_setup().notes_size;
            lost(
                FormatLoss::NotesSize,
                setup.notes_size.is_none() && old.is_some(),
            )
        }
        _ => None,
    }
}

/// ODF has one answer to a click for the whole presentation.
fn mixed_clicks(model: &Model) -> bool {
    let mut clicks = model
        .slides()
        .iter()
        .filter_map(|&id| model.slide_transition(id).ok())
        .map(|transition| transition.advance_click);
    let first = clicks.next();
    clicks.any(|click| Some(click) != first)
}

/// Comments on slides came with ODF 1.4.
fn odp_1_3(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Comment(_) => Some(FormatLoss::Comment),
        _ => odp(model, content),
    }
}

fn odp(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    plain_remarks(content).or_else(|| odp_extended(model, content))
}

fn odp_extended(model: &Model, content: NewContent<'_>) -> Option<FormatLoss> {
    match content {
        NewContent::Text(format) => text(format, |format| {
            odf::writes_slide_text(format) && !accounting(format)
        }),
        NewContent::PlainStyle => Some(FormatLoss::Style),
        NewContent::Drawing(drawing, _) => lost(FormatLoss::Path, !straight(drawing)),
        NewContent::Transition(new) => lost(
            FormatLoss::Transition,
            !odf::slides::transition::storable(new.effect),
        ),
        NewContent::Clicks => lost(FormatLoss::AdvanceClick, mixed_clicks(model)),
        NewContent::Sections => Some(FormatLoss::Sections),
        NewContent::Show(setup) => {
            let window = ShowKind::Window { scrollbar: false };
            if setup.kind != ShowKind::Presenter && setup.kind != window {
                return Some(FormatLoss::ShowKind);
            }
            let count = model.slides().len() as u32;
            if matches!(setup.pages, ShowPages::Range { last: Some(last), .. } if last != count) {
                return Some(FormatLoss::ShowPages);
            }
            lost(FormatLoss::ShowFlags, !setup.animations || !setup.narration)
        }
        _ => None,
    }
}
