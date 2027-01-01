//! Which text properties each file format holds. Writers refuse a new edit that states another one.
//! Conversions and pastes remove it first and name it as a loss.
use std::collections::BTreeSet;

use eoc_model::FormatProperty::{self, *};
use eoc_model::{Format, Model, ObjectId, Script, Snapshot};

use crate::{FileFormat, Result, odf};

const DOCX: &[FormatProperty] = &[Underline, Strike, Caps, SmallCaps, Baseline, AltLanguage];
const PPTX: &[FormatProperty] = &[WidthPercent, Position, SnapToGrid, Hidden];
const ODT: &[FormatProperty] = &[
    Spacing,
    WidthPercent,
    Position,
    Kern,
    SnapToGrid,
    Underline,
    Strike,
    Caps,
    SmallCaps,
    Baseline,
    AltLanguage,
];
/// The second language goes to the Asian or complex slot where it fits one.
const ODP: &[FormatProperty] = &[
    Spacing,
    WidthPercent,
    Position,
    Kern,
    SnapToGrid,
    Underline,
    Strike,
    Caps,
    SmallCaps,
    Baseline,
];

/// PowerPoint's own superscript and subscript, in 1/100000 of the size.
const SUPERSCRIPT: i32 = 30_000;
const SUBSCRIPT: i32 = -25_000;
/// Slide text without a stated limit is kerned from 12 points, here in half points.
const SLIDE_KERN: u32 = 24;

/// What text in `target` cannot hold. Sheets have their own writers and losses.
pub(crate) fn missing(target: FileFormat) -> &'static [FormatProperty] {
    match target {
        FileFormat::Docx(_) => DOCX,
        FileFormat::Pptx(_) => PPTX,
        FileFormat::Odt(_) => ODT,
        FileFormat::Odp(_) => ODP,
        FileFormat::Xlsx(_) | FileFormat::Ods(_) => &[],
    }
}

/// Whether a writer must refuse the format. A second language alone is never a reason.
pub(crate) fn refuses(format: &Format, target: FileFormat) -> bool {
    missing(target)
        .iter()
        .any(|&property| property != AltLanguage && format.states(property))
}

/// Changes the format to one that `target` holds and returns the names of what was lost.
pub fn hold(format: &mut Format, target: FileFormat) -> Vec<FormatProperty> {
    let mut lost = Vec::new();
    match target {
        FileFormat::Pptx(_) => {
            if let Some(script) = format.script.take()
                && format.baseline.is_none()
            {
                format.baseline = Some(match script {
                    Script::Baseline => 0,
                    Script::Superscript => SUPERSCRIPT,
                    Script::Subscript => SUBSCRIPT,
                });
            }
        }
        FileFormat::Docx(_) | FileFormat::Odt(_) | FileFormat::Odp(_) => {
            if let Some(rise) = format.baseline.take() {
                format.script = Some(match rise.signum() {
                    1 => Script::Superscript,
                    -1 => Script::Subscript,
                    _ => Script::Baseline,
                });
                if ![SUBSCRIPT, 0, SUPERSCRIPT].contains(&rise) {
                    lost.push(Baseline);
                }
            }
        }
        FileFormat::Xlsx(_) | FileFormat::Ods(_) => {}
    }
    if matches!(target, FileFormat::Odp(_)) && format.kern == Some(SLIDE_KERN) {
        format.kern = None;
    }
    for &property in missing(target) {
        if format.clear(property) {
            lost.push(property);
        }
    }
    if matches!(target, FileFormat::Odt(_) | FileFormat::Odp(_)) {
        if format
            .language
            .as_deref()
            .is_some_and(|tag| !odf::valid_language(tag))
        {
            format.clear(Language);
            lost.push(Language);
        }
        if format.alt_language.is_some() {
            let pair = languages(format.language.as_deref(), format.alt_language.as_deref());
            let pair = (pair.0.map(str::to_owned), pair.1.map(str::to_owned));
            if pair.1.is_none() {
                lost.push(AltLanguage);
            }
            (format.language, format.alt_language) = pair;
        }
    }
    lost
}

/// The slot beside the Latin one that ODF has for a language.
pub(crate) fn slot(tag: &str) -> Option<&'static str> {
    let primary = tag
        .split('-')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match primary.as_str() {
        "zh" | "ja" | "ko" | "yue" => Some("asian"),
        "ar" | "he" | "fa" | "ur" | "ps" | "sd" | "ug" | "yi" | "syr" | "dv" | "hi" | "mr"
        | "ne" | "sa" | "bn" | "as" | "pa" | "gu" | "or" | "ta" | "te" | "kn" | "ml" | "si"
        | "th" | "lo" | "my" | "km" | "bo" => Some("complex"),
        _ => None,
    }
}

/// The languages for ODF's Latin slot and for one of its others. DrawingML states the language of
/// the keyboard first, so Chinese text with an English second language changes places.
pub(crate) fn languages<'a>(
    first: Option<&'a str>,
    second: Option<&'a str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let fits = |tag: &&str| slot(tag).is_some() && odf::valid_language(tag);
    let Some(other) = second.filter(|tag| odf::valid_language(tag)) else {
        return (first, None);
    };
    if fits(&other) {
        (first, Some(other))
    } else if let Some(own) = first.filter(fits) {
        (Some(other), Some(own))
    } else {
        (first, None)
    }
}

pub(crate) type Losses = BTreeSet<(Option<ObjectId>, FormatProperty)>;

/// Notes what `hold` changes and loses while it passes over the formats of a document.
fn holder<'a>(
    target: FileFormat,
    changed: &'a mut bool,
    losses: &'a mut Losses,
) -> impl FnMut(Option<ObjectId>, &mut Format) + 'a {
    move |object, format| {
        let old = format.clone();
        losses.extend(hold(format, target).into_iter().map(|lost| (object, lost)));
        *changed |= old != *format;
    }
}

/// Changes all text of the model to what `target` holds.
pub(crate) fn hold_all(model: &mut Model, target: FileFormat) {
    model.change_formats(holder(target, &mut false, &mut Losses::new()));
}

/// The document with text that `target` holds, or `None` if it already does.
pub(crate) fn project(source: &Snapshot, target: FileFormat) -> Result<Option<(Snapshot, Losses)>> {
    let mut losses = Losses::new();
    let mut changed = false;
    let output =
        source.preview_edit(|tx| tx.change_formats(holder(target, &mut changed, &mut losses)))?;
    Ok(changed.then_some((output, losses)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use eoc_model::Underline as Line;

    use super::*;
    use crate::{Conformance, OdfVersion};

    #[test]
    fn a_format_keeps_what_the_target_holds_and_names_the_rest() {
        let text = |language: &str, second: &str| Format {
            language: Some(language.into()),
            alt_language: Some(second.into()),
            ..Format::default()
        };
        let odp = FileFormat::Odp(OdfVersion::default());
        for (old, new, lost) in [
            (("en-US", "zh-CN"), ("en-US", Some("zh-CN")), false),
            (("zh-CN", "en-US"), ("en-US", Some("zh-CN")), false),
            (("en-US", "ar-SA"), ("en-US", Some("ar-SA")), false),
            (("en-US", "fr-FR"), ("en-US", None), true),
            (("ja-JP", "not a tag"), ("ja-JP", None), true),
        ] {
            let mut format = text(old.0, old.1);
            let names = hold(&mut format, odp);
            assert_eq!(
                names,
                if lost { vec![AltLanguage] } else { vec![] },
                "{old:?}"
            );
            assert_eq!(format.language.as_deref(), Some(new.0));
            assert_eq!(format.alt_language.as_deref(), new.1);
            assert!(!refuses(&format, odp));
        }
        let mut rich = Format {
            font_size_hundredths_pt: NonZeroU32::new(1_800),
            underline: Some(Line::Wavy),
            baseline: Some(40_000),
            kern: Some(SLIDE_KERN),
            ..Format::default()
        };
        assert!(refuses(&rich, odp));
        assert_eq!(hold(&mut rich, odp), [Baseline, Underline]);
        assert_eq!(rich.script, Some(Script::Superscript));
        // Stating that text is plain loses nothing.
        let mut plain = Format {
            underline: Some(Line::None),
            baseline: Some(0),
            ..Format::default()
        };
        assert!(hold(&mut plain, FileFormat::Docx(Conformance::Transitional)).is_empty());
        let pptx = FileFormat::Pptx(Conformance::Transitional);
        assert!(hold(&mut rich, pptx).is_empty());
        assert_eq!((rich.script, rich.baseline), (None, Some(SUPERSCRIPT)));
    }
}
