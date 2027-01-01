//! Compile-time proof that data handed between threads needs no caller-side locking.

const fn shared<T: Send + Sync>() {}

const _: () = {
    shared::<eoc_model::Model>();
    shared::<eoc_model::Snapshot>();
    shared::<eoc_model::Document>();
    shared::<eoc_model::Calculation>();
    shared::<eoc_model::ChangeSet>();
    shared::<eoc_model::Table>();
    shared::<eoc_model::PictureData>();
    shared::<eoc_model::SlideMedia>();
    shared::<eoc_text::Fonts>();
    shared::<eoc_text::FontEnvironment>();
    shared::<eoc_text::PrinterMetrics>();
    shared::<eoc_text::TextLayout>();
    shared::<eoc_model::Shared<eoc_text::Cluster>>();
    shared::<eoc_text::Glyphs>();
    shared::<eoc_doc::OutputPage>();
    shared::<eoc_doc::Pagination>();
    shared::<eoc_table::calculation::Calculator>();
    shared::<eoc_table::calculation::Report>();
    shared::<eoc_io::Package>();
    shared::<eoc_io::LoadBatch>();
    shared::<eoc_io::delimited::Preview>();
    shared::<eoc_render::DisplayList>();
    shared::<eoc_render::CpuTile>();
    shared::<eoc_show::timeline::Timeline>();
    shared::<eoc_export::DocumentOutput<'static>>();
    shared::<crate::Session<'static>>();
    shared::<crate::View>();
};
