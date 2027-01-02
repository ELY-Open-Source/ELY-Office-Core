#![forbid(unsafe_code)]

mod base64;
mod beside;
mod blocks;
pub mod chart;
mod clean;
pub mod clipboard;
mod conversion;
mod deck;
pub mod delimited;
mod encryption;
mod external;
mod format;
mod graft;
mod held;
mod keep;
pub mod keys;
mod legacy;
mod limits;
mod loading;
pub mod math;
mod merge;
mod odf;
mod opc;
mod output;
mod parts;
mod probe;
pub mod recovery;
mod repair;
mod review;
mod settle;
mod sheet;
mod signature;
mod slides;
mod spread;
mod stream;
mod timestamp;
mod word;
mod written;
mod xml;

pub use clean::{CleanAction, CleanChange, MacroFreeCopy, SignatureImpact};
pub use conversion::{
    ChartDetail, Conversion, ConversionDifference, ConversionEffect, ConversionSubject,
    DocumentContent, DocumentDependency, DocumentDependencyKind, DocumentOmission, DocumentPart,
    DocumentRange, DocumentRangeOptions, DocumentSelection, NotePages, SectionPages,
    SheetDependency, SheetDependencyKind, SheetOmission, SheetRange, SheetRangeOptions,
    ShowConflict, ShowConflictKind, SlideDependency, SlideDependencyKind, SlideOmission,
    SlideRange, SlideRangeOptions, SplitCell,
};
pub use encryption::Encryption;
use eoc_model::memory::MemoryError;
use eoc_model::quota::{self, Quota};
use eoc_model::{Document, Model, ModelError, Object, ObjectId, Shape, Snapshot, TableError};
pub use external::{
    ExternalGrant, ExternalKind, ExternalLink, ExternalNotice, check_workbook_address,
};
pub use format::{Conformance, DocumentApp, FileFormat, ImportFormat, Input, OdfVersion};
pub use graft::SlidePasteTarget;
pub use held::hold;
pub use loading::{CheckProgress, LoadBatch, LoadProgress, Progress};
pub use merge::MergeData;
pub use opc::fonts::FontEntry;
pub use parts::PartInfo;
use parts::Parts;
pub use probe::{Probe, probe, probe_file};
pub use repair::{Repair, RepairedCopy, repair_copy};
pub use stream::{StreamPeaks, StreamPhase, StreamProgress};
pub use xml::MAX_DEPTH as MAX_XML_DEPTH;

/// The expanded size quota. It bounds a package, and the parts that are read and written in blocks.
pub const MAX_PACKAGE_BYTES: usize = Quota::ExpandedBytes.platform_default() as usize;
/// Largest tree or decoded content of one part, so that a repeat count cannot claim the whole quota.
pub(crate) const MAX_EXPANDED_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    CredentialRequired,
    InvalidCredential,
    Integrity,
    ProtectionRequired,
    InvalidXml,
    InvalidShowComment,
    InvalidSlideIndex,
    ShowCommentConflict,
    ShowCommentLimit,
    InvalidPackage,
    Unsupported,
    Unrepresentable,
    /// The target format has no equivalent of this slide's transition.
    UnsupportedTransition(eoc_model::SlideId),
    /// The target format has no equivalent of an animation target on this slide.
    UnsupportedAnimation(eoc_model::SlideId),
    /// The format cannot hold this option of a protected worksheet, which was changed. It is named like its field in
    /// `SheetPermissions`.
    UnsupportedPermission {
        sheet: eoc_model::ObjectId,
        option: &'static str,
    },
    Limit,
    ReadOnly,
    NeedsNewFile,
    ConfirmationRequired,
    SourceChanged,
    SourceLockPoisoned,
    InvalidRange,
    InvalidTextCell {
        row: u32,
        column: u32,
    },
    StaleLoad,
    Incomplete,
    Io(std::io::ErrorKind),
    Model(ModelError),
    Table(TableError),
    Image(eoc_render::ImageError),
    Memory(MemoryError),
}

impl Error {
    /// Whether the task ran out of a resource or was stopped, which says nothing about the content.
    pub(crate) fn interrupted(&self) -> bool {
        matches!(
            self,
            Self::Cancelled
                | Self::Limit
                | Self::Io(_)
                | Self::Memory(_)
                | Self::Model(ModelError::Memory(_) | ModelError::Cancelled)
                | Self::Image(eoc_render::ImageError::Memory(_))
        )
    }
}

impl From<MemoryError> for Error {
    fn from(value: MemoryError) -> Self {
        Self::Memory(value)
    }
}

impl From<eoc_render::ImageError> for Error {
    fn from(value: eoc_render::ImageError) -> Self {
        Self::Image(value)
    }
}

impl From<quota::Exceeded> for Error {
    fn from(_: quota::Exceeded) -> Self {
        Self::Limit
    }
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

impl From<TableError> for Error {
    fn from(value: TableError) -> Self {
        Self::Table(value)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

type Bounds = (i64, i64, u64, u64);

fn textbox(model: &Model, id: ObjectId) -> Result<(Bounds, &str)> {
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let Shape::TextBox(value) = &drawing.shape else {
        return Err(Error::Unrepresentable);
    };
    if model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok((
        (
            drawing.left_emu,
            drawing.top_emu,
            drawing.width_emu,
            drawing.height_emu,
        ),
        value,
    ))
}

pub struct Package {
    input: Input,
    read_only: bool,
    base: Snapshot,
    links: Vec<external::Binding>,
    parts: Parts,
    protection: Option<std::sync::Arc<encryption::Protection>>,
    imported: Option<legacy::Import>,
    source_cursor: std::sync::Mutex<()>,
    embedded_chart: Option<chart::EmbeddedChart>,
    grafts: std::sync::Mutex<Vec<graft::Graft>>,
    show_settings: Result<std::collections::BTreeMap<usize, eoc_model::SlideSettings>>,
    body: Progress,
    remaining: usize,
    loader: Option<eoc_model::Loader>,
}

fn has_word_structures(model: &Model) -> Result<bool> {
    if model.comments().next().is_some() {
        return Ok(true);
    }
    for id in model.walk() {
        if match model.object(id)? {
            Object::Table(_) => true,
            Object::Drawing(_) => {
                model.picture_layout(id)?.is_some()
                    || model.drawing_style(id)?.is_some()
                    || model.picture_anchor(id)?.is_some()
                    || model.picture_layer(id)?.is_some()
            }
            Object::Paragraph(_) => {
                !model.paragraph_properties(id)?.references.is_empty()
                    || !model.revisions(id)?.is_empty()
            }
            _ => false,
        } {
            return Ok(true);
        }
    }
    Ok(false)
}

fn same_references(
    expected: &[eoc_model::TextReference],
    actual: &[eoc_model::TextReference],
) -> bool {
    use eoc_model::ReferenceKind::{Endnote, Field, Footnote};
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(a, b)| {
            a.bytes == b.bytes
                && match (&a.kind, &b.kind) {
                    (Field(left), Field(right)) => {
                        left.dirty == right.dirty
                            && left.locked == right.locked
                            && left.code() == right.code()
                    }
                    // The body format is not part of the exchanged note content.
                    (Footnote(left), Footnote(right)) | (Endnote(left), Endnote(right)) => {
                        left.citation == right.citation && left.body == right.body
                    }
                    (a, b) => a == b,
                }
        })
}

/// Compares two drawings. The blocks in a box are compared by themselves.
fn same_drawing(expected: &eoc_model::Drawing, actual: &Object) -> bool {
    let Object::Drawing(actual) = actual else {
        return false;
    };
    let (eoc_model::Shape::StoryBox(a), eoc_model::Shape::StoryBox(b)) =
        (&expected.shape, &actual.shape)
    else {
        return expected == actual;
    };
    let frame = |d: &eoc_model::Drawing| (d.left_emu, d.top_emu, d.width_emu, d.height_emu);
    frame(expected) == frame(actual) && a.same_form(b)
}

fn verify_word_objects(out: &Parts, before: &Model, expected: &Model) -> Result<()> {
    let mut actual = Model::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    let odf = out.contains("mimetype");
    if odf {
        odf::read_range(
            out,
            DocumentApp::Doc,
            0..usize::MAX,
            &mut actual,
            &mut remaining,
        )?;
    } else {
        opc::Opc::open(out)?.read_range(0..usize::MAX, &mut actual, &mut remaining)?;
    }
    let pairs = blocks::pairs((!odf).then_some(before), expected, &actual)?;
    review::verify(expected, &actual, &pairs)?;
    let mut mapped = std::collections::BTreeMap::new();
    for (old, new) in pairs {
        if matches!(expected.object(old)?, Object::Paragraph(_)) {
            mapped.insert(old, new);
        }
        if let Object::Drawing(drawing) = expected.object(old)?
            && matches!(
                drawing.shape,
                eoc_model::Shape::Picture(_) | eoc_model::Shape::StoryBox(_)
            )
        {
            let default = eoc_model::PictureLayout::for_drawing(drawing);
            let layout = expected.picture_layout(old)?.unwrap_or(&default);
            let actual_anchor = actual.picture_anchor(new)?;
            // An ODF frame that belongs to the whole paragraph stays at its start while the text changes.
            let whole = odf
                && layout.wrap != eoc_model::WrapMode::Inline
                && layout.horizontal != eoc_model::HorizontalOrigin::Character
                && actual_anchor.is_some_and(|(_, at)| at == 0);
            let expected_anchor = expected
                .picture_anchor(old)?
                .map(|(id, at)| {
                    mapped
                        .get(&id)
                        .copied()
                        .map(|owner| (owner, if whole { 0 } else { at }))
                        .ok_or(Error::Unrepresentable)
                })
                .transpose()?;
            let actual_layer = actual.picture_layer(new)?;
            if expected
                .picture_layer(old)?
                .is_some_and(|layer| Some(layer) != actual_layer)
                || actual.picture_layout(new)?.unwrap_or(&default) != layout
                || actual_anchor != expected_anchor
                || actual.drawing_style(new)? != expected.drawing_style(old)?
                || !same_drawing(drawing, actual.object(new)?)
            {
                eprintln!("stage=word_picture_verify picture={old:?} code=Unrepresentable");
                return Err(Error::Unrepresentable);
            }
        }
        if !odf && matches!(expected.object(old)?, Object::Equation(_)) {
            let place = expected.picture_anchor(old)?;
            let place = place.and_then(|(id, at)| Some((*mapped.get(&id)?, at)));
            if actual.picture_anchor(new)? != place {
                eprintln!("stage=word_equation_verify equation={old:?} code=Unrepresentable");
                return Err(Error::Unrepresentable);
            }
        }
        match (expected.object(old)?, actual.object(new)?) {
            (Object::Paragraph(left), Object::Paragraph(right)) => {
                let refs = &expected.paragraph_properties(old)?.references;
                let found = &actual.paragraph_properties(new)?.references;
                if left != right || !same_references(refs, found) {
                    eprintln!(
                        "stage=word_references_verify paragraph={old:?} expected={} actual={}",
                        refs.len(),
                        found.len()
                    );
                    return Err(Error::Unrepresentable);
                }
            }
            (Object::Paragraph(_), _) | (_, Object::Paragraph(_)) => {
                return Err(Error::Unrepresentable);
            }
            (Object::Table(_), Object::Table(_)) => {}
            (Object::Table(_), _) | (_, Object::Table(_)) => return Err(Error::Unrepresentable),
            _ => {}
        }
    }
    Ok(())
}

impl Package {
    pub fn create(format: FileFormat) -> Result<(Self, Document)> {
        let parts = match format {
            FileFormat::Docx(class) | FileFormat::Xlsx(class) | FileFormat::Pptx(class) => {
                opc::blank(format.app(), class)?
            }
            FileFormat::Odt(v) | FileFormat::Ods(v) | FileFormat::Odp(v) => {
                odf::blank(format.app(), v)?
            }
        };
        Self::decode(parts, None, None)
    }

    pub fn open_file(file: &std::fs::File) -> Result<(Self, Document)> {
        Self::open_source(file, None, None)
            .inspect_err(|code| eprintln!("stage=package_open code={code:?}"))
    }

    pub fn open(bytes: &[u8]) -> Result<(Self, Document)> {
        Self::open_bytes(bytes, None, None)
            .inspect_err(|code| eprintln!("stage=package_open size={} code={code:?}", bytes.len()))
    }

    pub fn embedded_fonts(&self) -> Result<Vec<(String, &[u8])>> {
        if self.imported.is_some() {
            return Ok(Vec::new());
        }
        if self.parts.contains("mimetype") {
            odf::embedded_fonts(&self.parts)
        } else {
            if !opc::fonts::possible(&self.parts, self.input.app())? {
                return Ok(Vec::new());
            }
            opc::Opc::open(&self.parts)?.embedded_fonts()
        }
    }

    /// The fonts that an Office file describes. Nothing for other files.
    pub fn font_entries(&self) -> Result<Option<Vec<FontEntry>>> {
        if self.imported.is_some() || self.parts.contains("mimetype") {
            return Ok(None);
        }
        opc::Opc::open(&self.parts)?.font_entries().map(Some)
    }

    pub fn input(&self) -> Input {
        self.input
    }

    pub fn encode(&self, snapshot: &Snapshot) -> Result<Vec<u8>> {
        if self.imported.is_some() {
            return self
                .plan_conversion(snapshot, self.input.app().default_format())?
                .encode();
        }
        self.check_output(snapshot)?;
        let spaced = self.with_spaced_reports(snapshot);
        self.written(spaced.as_ref().unwrap_or(snapshot), None)
            .and_then(|parts| parts.encode())
            .and_then(|bytes| encryption::protect(self.protection.as_deref(), bytes))
            .inspect_err(|code| {
                eprintln!(
                    "stage=package_encode revision={} code={code:?}",
                    snapshot.version().revision
                )
            })
    }

    pub fn check_output(&self, snapshot: &Snapshot) -> Result<()> {
        if self.embedded_chart.is_some() {
            return Err(Error::Unrepresentable);
        }
        self.check_snapshot(snapshot)
    }

    fn check_snapshot(&self, snapshot: &Snapshot) -> Result<()> {
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if self.loader.is_some() || snapshot.version().external < self.base.version().external {
            return Err(Error::Incomplete);
        }
        if self.protection.as_ref().is_some_and(|p| !p.writable()) {
            return Err(Error::ProtectionRequired);
        }
        if self.input.app() == DocumentApp::Show {
            self.check_show_comment()?;
        }
        let after = snapshot.model();
        after.check_save()?;
        if after.comments().any(|(_, comment)| {
            !matches!(
                (self.input.app(), &comment.target),
                (DocumentApp::Doc, eoc_model::CommentTarget::Text { .. })
                    | (DocumentApp::Table, eoc_model::CommentTarget::Cell(_))
                    | (DocumentApp::Show, eoc_model::CommentTarget::Slide { .. })
            )
        }) {
            return Err(Error::Unrepresentable);
        }
        for id in after.walk() {
            if let eoc_model::Object::Table(table) = after.object(id)? {
                // The data of a chart on a slide is saved with its workbook.
                let data = matches!(
                    self.input,
                    Input::Document(FileFormat::Pptx(_)) | Input::Template(FileFormat::Pptx(_))
                ) && after.slide_frame(id)?.is_none();
                if !data
                    && (!table.annotations().is_empty()
                        || !table.structured_tables().is_empty()
                        || !table.pivots().is_empty()
                        || !table.filters().is_empty())
                    && !matches!(
                        self.input,
                        Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
                    )
                    && !(matches!(
                        self.input,
                        Input::Document(FileFormat::Ods(_)) | Input::Template(FileFormat::Ods(_))
                    ) && table.structured_tables().is_empty()
                        && table.annotations().sparklines.is_empty()
                        && table
                            .filters()
                            .iter()
                            .all(|filter| filter.table_id.is_none()))
                {
                    return Err(Error::Unrepresentable);
                }
                if self.input.app() == DocumentApp::Doc {
                    if after.object_style(id)?.is_some()
                        || table.cells().any(|(_, cell)| cell.style.is_some())
                    {
                        return Err(Error::Unrepresentable);
                    }
                } else if table.document_layout().is_some()
                    && (self.input.app() != DocumentApp::Show || after.slide_frame(id)?.is_none())
                {
                    return Err(Error::Unrepresentable);
                }
            }
            if (self.input.app() != DocumentApp::Doc || self.parts.contains("mimetype"))
                && (after.picture_layer(id)?.is_some() || !self.keeps_anchor(after, id)?)
                || self.input.app() != DocumentApp::Show
                    && after.drawing_style(id)?.is_some_and(|s| {
                        self.input.app() != DocumentApp::Doc
                            || self.parts.contains("mimetype")
                            || !s.transform_only()
                            || !matches!(
                                after.object(id),
                                Ok(Object::Drawing(eoc_model::Drawing {
                                    shape: eoc_model::Shape::Picture(_),
                                    ..
                                }))
                            )
                    })
                || (self.input.app() != DocumentApp::Doc && after.picture_layout(id)?.is_some())
                || (self.input.app() == DocumentApp::Table && !after.text_formats(id)?.is_empty())
            {
                return Err(Error::Unrepresentable);
            }
        }
        if self.input.app() != DocumentApp::Doc && (after.has_styles() || after.theme().is_some()) {
            return Err(Error::Unrepresentable);
        }
        for key in after.style_ids() {
            if after.named_style(key)?.is_none() {
                return Err(Error::Unrepresentable);
            }
        }
        if self.parts.contains("mimetype") && self.input.app() == DocumentApp::Doc {
            if after.theme().is_some() {
                return Err(Error::Unrepresentable);
            }
            for id in after.walk() {
                if matches!(after.object(id)?, eoc_model::Object::Paragraph(_)) {
                    let props = after.paragraph_properties(id)?;
                    if !props.breaks.is_empty() || !props.controls.is_empty() {
                        return Err(Error::Unrepresentable);
                    }
                }
            }
        }
        Ok(())
    }

    // An ODF frame stays where the source has it, so only text edits may move its picture.
    fn keeps_anchor(&self, after: &Model, id: ObjectId) -> Result<bool> {
        let Some((owner, at)) = after.picture_anchor(id)? else {
            return Ok(true);
        };
        let before = self.base.model();
        if self.input.app() != DocumentApp::Doc || before.object(id).is_err() {
            return Ok(false);
        }
        let Some((old, byte)) = before.picture_anchor(id)? else {
            return Ok(false);
        };
        Ok(old == owner && (byte == at || before.object(owner)? != after.object(owner)?))
    }

    fn output(&self, snapshot: &Snapshot) -> Result<Parts> {
        self.output_for(snapshot, None)
    }

    fn with_cell_blocks(&self, snapshot: &Snapshot) -> Result<Option<Snapshot>> {
        if self.input.app() != DocumentApp::Doc || self.parts.contains("mimetype") {
            return Ok(None);
        }
        let tables = blocks::plain_tables(snapshot.model());
        if tables.is_empty() {
            return Ok(None);
        }
        let adopted =
            snapshot.preview_edit(|tx| tables.into_iter().try_for_each(|id| tx.adopt_cells(id)))?;
        Ok(Some(adopted))
    }

    /// PowerPoint draws the scale of the file and looks for no other one. OpenDocument has no place
    /// for it.
    fn with_found_fits(&self, snapshot: &Snapshot) -> Result<Option<Snapshot>> {
        if self.input.app() != DocumentApp::Show || self.parts.contains("mimetype") {
            return Ok(None);
        }
        let fits = snapshot.model().found_fits()?;
        if fits.is_empty() {
            return Ok(None);
        }
        let stated = snapshot.preview_edit(|tx| {
            for (id, fit) in fits {
                let mut design = tx.model().box_design(id)?.cloned().unwrap_or_default();
                design.properties.fit = Some(fit);
                tx.set_box_design(id, design)?;
            }
            Ok(())
        })?;
        Ok(Some(stated))
    }

    /// The reports of older files with the cells that Excel needs. A recovery point has to keep them where
    /// the document has them, so only a saved file gets this.
    fn with_spaced_reports(&self, snapshot: &Snapshot) -> Option<Snapshot> {
        let book = matches!(
            self.input,
            Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
        );
        book.then(|| eoc_table::pivot::spaced(snapshot).0).flatten()
    }

    fn output_for(&self, snapshot: &Snapshot, target: Option<FileFormat>) -> Result<Parts> {
        self.check_output(snapshot)?;
        if self.imported.is_some() {
            return Err(Error::NeedsNewFile);
        }
        self.written(snapshot, target)
    }

    fn written(&self, snapshot: &Snapshot, target: Option<FileFormat>) -> Result<Parts> {
        let adopted = self.with_cell_blocks(snapshot)?;
        let snapshot = adopted.as_ref().unwrap_or(snapshot);
        let fitted = self.with_found_fits(snapshot)?;
        let snapshot = fitted.as_ref().unwrap_or(snapshot);
        let before = self.base.model();
        let after = snapshot.model();
        let staged = stream::stage(&self.parts, snapshot)?;
        let source = staged.as_ref().unwrap_or(&self.parts);
        let mut out = source.clone();
        if snapshot.content_id() != self.base.content_id()
            || !matches!(self.input, Input::Document(_))
        {
            if self.input.app() == DocumentApp::Show {
                out = self.write_model(after, &self.grafts()?)?;
            } else if source.contains("mimetype") {
                odf::write(self.input, source, before, after, &mut out)
                    .inspect_err(|code| eprintln!("stage=odf_write code={code:?}"))?;
            } else {
                let joined = if self.input.app() == DocumentApp::Doc {
                    word::join_source(source, before, after)?
                } else {
                    None
                };
                let (source, before) = match &joined {
                    Some((parts, model)) => {
                        out = parts.clone();
                        (parts, model)
                    }
                    None => (source, before),
                };
                let divided = if self.input.app() == DocumentApp::Doc {
                    word::divide_source(source, before, after)?
                } else {
                    None
                };
                let (source, before, after) = match &divided {
                    Some((parts, before, after)) => {
                        out = parts.clone();
                        (parts, before, after)
                    }
                    None => (source, before, after),
                };
                opc::Opc::open(source)?
                    .write(before, after, &mut out)
                    .inspect_err(|code| eprintln!("stage=opc_write code={code:?}"))?;
            }
        }
        if self.input.app() == DocumentApp::Table && snapshot.content_id() != self.base.content_id()
            || snapshot.calculated_cells().next().is_some()
            || snapshot.recalculate_on_load().is_some()
            || snapshot.spills().next().is_some()
            || snapshot.pending_formulas().next().is_some()
        {
            match self.input {
                Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_)) => {
                    if before.calculation_settings() != after.calculation_settings() {
                        sheet::settings::write(&mut out, after.calculation_settings())
                            .inspect_err(|code| {
                                eprintln!("stage=xlsx_calculation_settings code={code:?}")
                            })?;
                    }
                    sheet::cache::write(&mut out, before, snapshot, after.order())
                        .inspect_err(|code| eprintln!("stage=worksheet_cache code={code:?}"))?;
                    sheet::drawings::charts(source, &self.base, snapshot, &mut out)
                        .inspect_err(|code| eprintln!("stage=worksheet_charts code={code:?}"))?;
                    if before.order() != after.order() || sheet::metadata_changed(before, after) {
                        opc::sheet_refs::dependents(source, &mut out, before, after).inspect_err(
                            |code| eprintln!("stage=worksheet_dependents code={code:?}"),
                        )?;
                    }
                }
                Input::Document(format @ FileFormat::Ods(_))
                | Input::Template(format @ FileFormat::Ods(_))
                    if matches!(target, Some(FileFormat::Xlsx(_))) =>
                {
                    // Only the private ODS intermediate omits flags that are restored on the XLSX model.
                    conversion::write_settings(after, &mut out, format)?;
                    odf::sheet::cache::write_values(&mut out, before, snapshot)?
                }
                Input::Document(FileFormat::Ods(_)) | Input::Template(FileFormat::Ods(_))
                    if snapshot.recalculate_on_load().is_none() =>
                {
                    if before.calculation_settings() != after.calculation_settings() {
                        odf::sheet::settings::write(&mut out, after.calculation_settings())
                            .inspect_err(|code| {
                                eprintln!("stage=ods_calculation_settings code={code:?}")
                            })?;
                    }
                    odf::sheet::cache::write(&mut out, before, snapshot)?
                }
                _ => return Err(Error::Unrepresentable),
            }
        }
        // The model does not hold the new content of links, so the comparison comes before it.
        if self.input.app() == DocumentApp::Doc
            && (has_word_structures(before)? || has_word_structures(after)?)
        {
            verify_word_objects(&out, before, after).inspect_err(|code| {
                eprintln!(
                    "stage=word_objects_verify revision={} code={code:?}",
                    snapshot.version().revision
                )
            })?;
        }
        self.write_links(snapshot, &mut out)?;
        Ok(out)
    }
}
