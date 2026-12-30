#![forbid(unsafe_code)]

mod lists;
mod pages;
mod paste;
mod template;

pub use lists::{ListLabel, list_labels};
pub use pages::{FieldError, PageContext, PageLayout, PageText, page_layout, page_text};
pub use paste::paste_paragraphs;
pub use template::{Template, apply_template};
