//! HTML and RTF of the clipboard. The host adds and removes the envelope of its platform.

mod blocks;
mod build;
mod cells;
mod html;
mod lists;
mod rtf;
mod slides;
#[cfg(test)]
mod tests;

use std::ops::Range;

use eoc_model::Clip;
use eoc_table::format::Culture;

use crate::{ConversionDifference, Result};

/// A fragment with a source of its own.
pub struct Imported {
    pub clip: Clip,
    /// What the clip cannot hold, with its place in the fragment.
    pub differences: Vec<ConversionDifference>,
}

/// Nothing when the text shows nothing. `culture` reads numbers of which a spreadsheet states only the shown text.
pub fn read_html(
    text: &str,
    fragment: Option<Range<usize>>,
    culture: Culture,
) -> Result<Option<Imported>> {
    html::read(text, fragment, culture)
}

/// A fragment for other programs.
pub struct Html {
    /// CF_HTML puts Version, StartHTML, EndHTML, StartFragment and EndFragment before it, counted from its own start.
    pub text: String,
    /// The fragment in bytes of `text`, which does not count the header.
    pub fragment: Range<usize>,
    /// What the format cannot hold, with the object or the cells it belongs to.
    pub differences: Vec<ConversionDifference>,
}

pub fn write_html(clip: &Clip) -> Result<Html> {
    html::write(clip)
}

/// Read RTF, or nothing when it shows nothing.
pub fn read_rtf(bytes: &[u8]) -> Result<Option<Imported>> {
    rtf::read(bytes)
}

pub struct Rtf {
    pub bytes: Vec<u8>,
    /// What the format cannot hold, with the object or the cells it belongs to.
    pub differences: Vec<ConversionDifference>,
}

pub fn write_rtf(clip: &Clip) -> Result<Rtf> {
    rtf::write(clip)
}

/// Addresses that open a page, a mail or a place in the document. Everything else could run something.
fn safe_target(href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.len() > 8192 || href.chars().any(char::is_control) {
        return None;
    }
    if let Some(name) = href.strip_prefix('#') {
        return (!name.is_empty()).then(|| href.to_owned());
    }
    let (scheme, rest) = href.split_once(':')?;
    let known = ["http", "https", "mailto", "ftp", "tel"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known));
    (known && !rest.is_empty()).then(|| href.to_owned())
}
