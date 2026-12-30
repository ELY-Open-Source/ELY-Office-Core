use std::borrow::Cow;

use eoc_model::Model;

use crate::PrintOptions;

pub(super) fn effective<'a>(options: &'a PrintOptions, model: &Model) -> Cow<'a, PrintOptions> {
    if options.printer.is_none() || model.word_settings().enabled("usePrinterMetrics") {
        return Cow::Borrowed(options);
    }
    Cow::Owned(PrintOptions {
        printer: None,
        ..options.clone()
    })
}
