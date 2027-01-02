#![forbid(unsafe_code)]

mod compare;
mod letters;
mod lists;
mod metrics;
mod pages;
mod paginate;
mod paste;
mod references;
mod review;
mod shown;
mod spelling;
mod template;
mod wrap;

pub use compare::*;
pub use letters::{LetterCase, change_case};
pub use lists::{ListLabel, list_labels};
pub use pages::{FieldError, PageContext, PageLayout, PageText, page_layout, page_text};
pub use paginate::*;
pub use paste::{BodyPaste, paste_body, paste_paragraphs};
pub use references::*;
pub use review::*;
pub use shown::Shown;
pub use spelling::*;
pub use template::{Template, apply_template};
pub use wrap::*;
