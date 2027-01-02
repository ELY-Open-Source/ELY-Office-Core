use std::fmt::Debug;

use eoc::desk::{Cause, form::Misfit};
use eoc::doc::{FieldError, PaginationError, ReferenceError};
use eoc::export::image::PageError;
use eoc::export::sheet::SheetError;
use eoc::export::{OutputError, PdfError, show};
use eoc::model::memory::MemoryError;
use eoc::model::{
    Capability, CellAddress, DiagnosticKind, Location, ModelError, ObjectId, SlideOverflowTarget,
    TableError, UnreadContent, UnreadPlace,
};
use eoc::render::{ImageError, RenderError};
use eoc::show::preflight::VisibilityError;
use eoc::show::{morph, preview, session, timeline, transition};
use eoc::table::calculation;
use eoc::text::LayoutError;
use eoc::{FileError, TypesetError, WorkbookSaveError};
use serde_json::{Map, Value, json};

/// PRD 11.1 codes the command line can return, plus InvalidArgument for bad input to the tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    InvalidArgument,
    Unsupported,
    Corrupt,
    PasswordRequired,
    InvalidPassword,
    ProtectionUnavailable,
    ReadOnly,
    StaleRevision,
    Conflict,
    CommitUnknown,
    InvalidHandle,
    VersionMismatch,
    CalculationFailed,
    LossySave,
    ResourceLimit,
    Cancelled,
    IoError,
    InternalError,
}

impl Code {
    pub const ALL: [Self; 18] = [
        Self::InvalidArgument,
        Self::Unsupported,
        Self::Corrupt,
        Self::PasswordRequired,
        Self::InvalidPassword,
        Self::ProtectionUnavailable,
        Self::ReadOnly,
        Self::StaleRevision,
        Self::Conflict,
        Self::CommitUnknown,
        Self::InvalidHandle,
        Self::VersionMismatch,
        Self::CalculationFailed,
        Self::LossySave,
        Self::ResourceLimit,
        Self::Cancelled,
        Self::IoError,
        Self::InternalError,
    ];

    /// Published numbers. 20 is VersionMismatch and 25 stays reserved for DeviceLost.
    pub fn exit(self) -> u8 {
        match self {
            Self::InvalidArgument => 2,
            Self::Unsupported => 10,
            Self::Corrupt => 11,
            Self::PasswordRequired => 12,
            Self::InvalidPassword => 13,
            Self::ProtectionUnavailable => 14,
            Self::ReadOnly => 15,
            Self::StaleRevision => 16,
            Self::Conflict => 17,
            Self::CommitUnknown => 18,
            Self::InvalidHandle => 19,
            Self::VersionMismatch => 20,
            Self::CalculationFailed => 21,
            Self::LossySave => 22,
            Self::ResourceLimit => 23,
            Self::Cancelled => 24,
            Self::IoError => 26,
            Self::InternalError => 27,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidArgument => "cli.error.invalid_argument",
            Self::Unsupported => "cli.error.unsupported",
            Self::Corrupt => "cli.error.corrupt",
            Self::PasswordRequired => "cli.error.password_required",
            Self::InvalidPassword => "cli.error.invalid_password",
            Self::ProtectionUnavailable => "cli.error.protection_unavailable",
            Self::ReadOnly => "cli.error.read_only",
            Self::StaleRevision => "cli.error.stale_revision",
            Self::Conflict => "cli.error.conflict",
            Self::CommitUnknown => "cli.error.commit_unknown",
            Self::InvalidHandle => "cli.error.invalid_handle",
            Self::VersionMismatch => "cli.error.version_mismatch",
            Self::CalculationFailed => "cli.error.calculation_failed",
            Self::LossySave => "cli.error.lossy_save",
            Self::ResourceLimit => "cli.error.resource_limit",
            Self::Cancelled => "cli.error.cancelled",
            Self::IoError => "cli.error.io",
            Self::InternalError => "cli.error.internal",
        }
    }

    fn retryable(self) -> bool {
        matches!(self, Self::ResourceLimit | Self::Cancelled | Self::IoError)
    }

    fn choices(self) -> &'static [&'static str] {
        match self {
            Self::PasswordRequired | Self::InvalidPassword => &["supply_password"],
            Self::StaleRevision | Self::Conflict => &["inspect_again"],
            Self::CommitUnknown => &["check_outputs"],
            Self::LossySave => &["confirm_loss", "choose_format"],
            Self::ReadOnly => &["choose_new_file"],
            Self::ResourceLimit | Self::Cancelled | Self::IoError => &["retry"],
            _ => &[],
        }
    }
}

/// Object identifiers are resolved to source indexes when the failure is reported.
#[derive(Clone, Debug, PartialEq)]
pub enum Site {
    Object(ObjectId),
    Cell(CellAddress),
    Place(Location),
}

#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    pub reason: String,
    pub site: Option<Site>,
    pub fields: Map<String, Value>,
}

pub type Result<T> = std::result::Result<T, Failure>;

/// The variant name of a public SDK error, without its payload.
pub fn variant(value: &impl Debug) -> String {
    let text = format!("{value:?}");
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    text[..end].to_owned()
}

impl Failure {
    pub fn new(code: Code, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
            site: None,
            fields: Map::new(),
        }
    }

    pub fn argument(reason: impl Into<String>) -> Self {
        Self::new(Code::InvalidArgument, reason)
    }

    pub fn cancelled() -> Self {
        Self::new(Code::Cancelled, "Cancelled")
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_owned(), value.into());
        self
    }

    pub fn at(mut self, site: Site) -> Self {
        self.site.get_or_insert(site);
        self
    }

    /// The envelope's error member. The caller adds a resolved location where it has a snapshot.
    pub fn json(&self) -> Value {
        let mut value = json!({
            "code": format!("{:?}", self.code),
            "reason": self.reason,
            "message": self.code.message(),
            "retryable": self.code.retryable(),
            "commit": if self.code == Code::CommitUnknown { "unknown" } else { "none" },
            "choices": self.code.choices(),
        });
        if let Value::Object(map) = &mut value {
            map.extend(self.fields.clone());
        }
        value
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::new(Code::IoError, variant(&error.kind()))
    }
}

impl From<MemoryError> for Failure {
    fn from(error: MemoryError) -> Self {
        let code = match error {
            MemoryError::InvalidLimits => Code::InvalidArgument,
            _ => Code::ResourceLimit,
        };
        let failure = Self::new(code, variant(&error));
        match error {
            MemoryError::Limit(exceeded) => failure
                .with("limit", exceeded.limit)
                .with("needed", exceeded.after),
            _ => failure,
        }
    }
}

impl From<ModelError> for Failure {
    fn from(error: ModelError) -> Self {
        use ModelError::*;
        let code = match error {
            Memory(source) => return source.into(),
            Cancelled => Code::Cancelled,
            ResourceLimit | IdExhausted | VersionExhausted => Code::ResourceLimit,
            InternalError => Code::InternalError,
            WrongDocument => Code::InvalidHandle,
            ReadOnly => Code::ReadOnly,
            Restricted {
                level: Capability::Reject,
                ..
            } => Code::Unsupported,
            Restricted { .. } => Code::ReadOnly,
            FormatLoss { .. } => Code::Unsupported,
            UnconfirmedCell(_) => Code::CalculationFailed,
            StaleRevision { .. } | StaleCalculation { .. } | StaleExternal { .. } => {
                Code::StaleRevision
            }
            _ => Code::InvalidArgument,
        };
        let failure = Self::new(code, variant(&error));
        match error {
            StaleRevision { expected, actual }
            | StaleCalculation { expected, actual }
            | StaleExternal { expected, actual } => {
                failure.with("expected", expected).with("actual", actual)
            }
            Restricted {
                object,
                level,
                reason,
            } => {
                let failure = failure
                    .with("level", format!("{level:?}"))
                    .with("restriction", format!("{reason:?}"));
                let protected = matches!(
                    reason,
                    DiagnosticKind::ProtectedRegion | DiagnosticKind::ProtectedStructure
                );
                // Another file does not help here. What does is added where the place is known.
                let failure = if protected {
                    failure.with("choices", json!([]))
                } else {
                    failure
                };
                match object {
                    Some(id) => failure.at(Site::Object(id)),
                    None => failure,
                }
            }
            FormatLoss { loss, place } => {
                let mut failure = failure.with("detail", loss.name());
                if let Some(series) = place.series {
                    failure = failure.with("series", series);
                }
                if let Some(drawing) = place.drawing {
                    failure = failure.with("drawing", drawing);
                }
                match place.object {
                    Some(object) => failure.at(Site::Object(object)),
                    None => failure,
                }
            }
            UnconfirmedCell(at) | InvalidCell(at) | CellContent(at) | DuplicateCell(at)
            | InvalidNumber(at) => failure.at(Site::Cell(at)),
            MissingObject(id) | SelfReference(id) | SheetInUse(id) => failure.at(Site::Object(id)),
            ObjectInUse { target, .. } => failure.at(Site::Object(target)),
            ChartInUse { sheet, drawing } => {
                failure.with("drawing", drawing).at(Site::Object(sheet))
            }
            InvalidPosition { index, len } => failure.with("index", index).with("length", len),
            _ => failure,
        }
    }
}

impl From<Cause> for Failure {
    fn from(cause: Cause) -> Self {
        match cause {
            Cause::Model(error) => error.into(),
            Cause::File(error) => error.into(),
            Cause::Render(error) => error.into(),
            // These belong to views, clips, calculations and refreshes, which no operation has.
            Cause::InvalidPattern
            | Cause::MissingView
            | Cause::ViewInUse
            | Cause::MissingClip
            | Cause::Calculation
            | Cause::Pivot(_) => Self::new(Code::InternalError, variant(&cause)),
        }
    }
}

impl From<Misfit> for Failure {
    fn from(misfit: Misfit) -> Self {
        match misfit {
            Misfit::Name | Misfit::Extra | Misfit::Field(_) => Self::argument("InvalidAction"),
            Misfit::Path => Self::argument("MissingObject"),
            Misfit::Range => Self::argument("InvalidCellRange"),
            Misfit::RangeSize { rows, columns } => Self::argument("RangeSize")
                .with("rows", rows)
                .with("columns", columns),
            Misfit::Format => Self::argument("InvalidFormat"),
            Misfit::CellFormat => Self::new(Code::Unsupported, "CellTextFormat"),
            Misfit::Position => Self::argument("InvalidPosition"),
        }
    }
}

impl From<TableError> for Failure {
    fn from(error: TableError) -> Self {
        let code = match error {
            TableError::ResourceLimit | TableError::NestingLimit => Code::ResourceLimit,
            _ => Code::InvalidArgument,
        };
        Self::new(code, variant(&error))
    }
}

impl From<LayoutError> for Failure {
    fn from(error: LayoutError) -> Self {
        let code = match error {
            LayoutError::Memory(source) => return source.into(),
            LayoutError::ResourceLimit => Code::ResourceLimit,
            LayoutError::Io(_) => Code::IoError,
            LayoutError::FontChanged => Code::Conflict,
            LayoutError::InvalidFont => Code::Corrupt,
            _ => Code::Unsupported,
        };
        Self::new(code, variant(&error))
    }
}

impl From<ImageError> for Failure {
    fn from(error: ImageError) -> Self {
        let code = match error {
            ImageError::Font(source) => return source.into(),
            ImageError::Memory(source) => return source.into(),
            ImageError::ResourceLimit => Code::ResourceLimit,
            ImageError::Unsupported | ImageError::ExternalContent => Code::Unsupported,
            _ => Code::Corrupt,
        };
        Self::new(code, variant(&error))
    }
}

impl From<RenderError> for Failure {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Model(source) => source.into(),
            RenderError::Image(source) => source.into(),
            RenderError::Layout(source) => source.into(),
            RenderError::Memory(source) => source.into(),
            RenderError::ResourceLimit => Self::new(Code::ResourceLimit, "ResourceLimit"),
            RenderError::UnsupportedObject(id) => {
                Self::new(Code::Unsupported, "UnsupportedObject").at(Site::Object(id))
            }
            RenderError::StaleFrame => Self::new(Code::StaleRevision, "StaleFrame"),
            _ => Self::new(Code::Unsupported, variant(&error)),
        }
    }
}

impl From<FileError> for Failure {
    fn from(error: FileError) -> Self {
        use FileError::*;
        let code = match error {
            Model(source) => return source.into(),
            Table(source) => return source.into(),
            Image(source) => return source.into(),
            Memory(source) => return source.into(),
            Cancelled => Code::Cancelled,
            CredentialRequired => Code::PasswordRequired,
            InvalidCredential => Code::InvalidPassword,
            ProtectionRequired => Code::ProtectionUnavailable,
            Integrity | InvalidXml | InvalidShowComment | InvalidSlideIndex | InvalidPackage => {
                Code::Corrupt
            }
            ShowCommentLimit | Limit => Code::ResourceLimit,
            ReadOnly | NeedsNewFile => Code::ReadOnly,
            ConfirmationRequired => Code::LossySave,
            SourceChanged | ShowCommentConflict => Code::Conflict,
            SourceLockPoisoned => Code::InternalError,
            StaleLoad => Code::StaleRevision,
            InvalidRange => Code::InvalidArgument,
            Io(_) => Code::IoError,
            Unsupported
            | Unrepresentable
            | UnsupportedTransition(_)
            | UnsupportedAnimation(_)
            | UnsupportedPermission { .. }
            | Incomplete
            | InvalidTextCell { .. } => Code::Unsupported,
        };
        let failure = Self::new(code, variant(&error));
        match error {
            Io(kind) => Self::new(code, variant(&kind)),
            InvalidTextCell { row, column } => failure.with("row", row).with("column", column),
            UnsupportedPermission { option, .. } => failure.with("option", option),
            _ => failure,
        }
    }
}

impl From<TypesetError> for Failure {
    fn from(error: TypesetError) -> Self {
        match error {
            TypesetError::Model(source) => source.into(),
            TypesetError::File(source) => source.into(),
            TypesetError::Layout(source) => source.into(),
            TypesetError::Render(source) => source.into(),
        }
    }
}

impl From<calculation::Error> for Failure {
    fn from(error: calculation::Error) -> Self {
        let code = match error {
            calculation::Error::Model(source) => return source.into(),
            calculation::Error::Cancelled => Code::Cancelled,
            calculation::Error::InvalidSettings => Code::InvalidArgument,
            calculation::Error::UnstableSpill => Code::CalculationFailed,
            calculation::Error::Thread(_) | calculation::Error::ThreadPanicked => {
                Code::InternalError
            }
        };
        Self::new(code, variant(&error))
    }
}

impl From<WorkbookSaveError> for Failure {
    fn from(error: WorkbookSaveError) -> Self {
        match error {
            WorkbookSaveError::File(source) => source.into(),
            WorkbookSaveError::Calculation(source) => source.into(),
            WorkbookSaveError::Failed(cells) => {
                let failure =
                    Self::new(Code::CalculationFailed, "Failed").with("failed_cells", cells.len());
                match cells.first_key_value() {
                    Some((&at, why)) => failure.with("cause", variant(why)).at(Site::Cell(at)),
                    None => failure,
                }
            }
            WorkbookSaveError::RecalculateOrSaveAs(at) => {
                Self::new(Code::CalculationFailed, "RecalculateOrSaveAs").at(Site::Cell(at))
            }
        }
    }
}

impl From<PdfError> for Failure {
    fn from(error: PdfError) -> Self {
        let failure = |code| Self::new(code, variant(&error));
        match error {
            PdfError::Cancelled => failure(Code::Cancelled),
            PdfError::ResourceLimit => failure(Code::ResourceLimit),
            PdfError::Model(source) => source.into(),
            PdfError::Font { source, .. } => source.into(),
            PdfError::Image { object, source } => Self::from(source).at(Site::Object(object)),
            PdfError::InvalidText(id)
            | PdfError::Unsupported(id)
            | PdfError::UnsupportedLink(id)
            | PdfError::MissingDestination(id) => failure(Code::Unsupported).at(Site::Object(id)),
            PdfError::InvalidStructure => failure(Code::InternalError),
            PdfError::InvalidLanguage | PdfError::InvalidProperty => failure(Code::InvalidArgument),
            PdfError::InvalidPage(_)
            | PdfError::UnsupportedGlyph { .. }
            | PdfError::EmbeddingDenied(_) => failure(Code::Unsupported),
        }
    }
}

impl From<ReferenceError> for Failure {
    fn from(error: ReferenceError) -> Self {
        use ReferenceError::*;
        let failure = Self::new(Code::Unsupported, variant(&error));
        match error {
            Model(source) => source.into(),
            DuplicateBookmark { duplicate, .. } => failure.at(Site::Object(duplicate.paragraph)),
            InvalidField(id)
            | LockedField(id)
            | MissingMergeValue(id)
            | InvalidContents(id)
            | InvalidSequence(id)
            | Circular(id)
            | Unstable(id)
            | MissingBookmark { field: id, .. }
            | MissingPage { field: id, .. }
            | InvalidPage { field: id, .. }
            | Overlap { field: id, .. } => failure.at(Site::Object(id.paragraph)),
            InvalidMergeMapping => failure,
        }
    }
}

impl From<PaginationError> for Failure {
    fn from(error: PaginationError) -> Self {
        use PaginationError::*;
        let failure = Self::new(Code::Unsupported, variant(&error));
        match error {
            Model(source) => source.into(),
            Layout(source) => source.into(),
            Reference(source) => source.into(),
            Table(source) => source.into(),
            Field(FieldError::Model(source)) => source.into(),
            Field(
                FieldError::MissingStart(object)
                | FieldError::MissingReference {
                    section: object, ..
                },
            ) => failure.at(Site::Object(object)),
            Render { object, reason } => Self::from(reason).at(Site::Object(object)),
            ResourceLimit => Self::new(Code::ResourceLimit, "ResourceLimit"),
            MissingGlyph {
                object, physical, ..
            } => failure.with("page", physical).at(Site::Object(object)),
            InvalidHyphen { object, .. }
            | MissingDate(object)
            | Unsupported(object)
            | Overflow(object)
            | UnstablePlacement {
                paragraph: object, ..
            } => failure.at(Site::Object(object)),
            _ => failure,
        }
    }
}

/// One item that the source has and the document model does not.
pub fn unread(item: &UnreadContent) -> Value {
    let place = match item.place {
        UnreadPlace::After(_) | UnreadPlace::Inside(_) => "body",
        UnreadPlace::Running { footer: false, .. } => "header",
        UnreadPlace::Running { footer: true, .. } => "footer",
    };
    json!({
        "kind": format!("{:?}", item.kind),
        "place": place,
        "part": item.part.as_ref(),
        "source_bytes": [item.bytes.start, item.bytes.end],
    })
}

impl From<OutputError> for Failure {
    fn from(error: OutputError) -> Self {
        match error {
            OutputError::Pagination(source) => source.into(),
            OutputError::BodyOverflow {
                physical,
                first,
                by_source,
            } => {
                let every = if by_source { "source" } else { "eoc" };
                Self::new(Code::LossySave, "BodyOverflow")
                    .with("page", physical)
                    .with("cause", format!("{:?}", first.cause))
                    .with("cut_by", every)
                    .with("bytes", json!([first.bytes.start, first.bytes.end]))
                    .at(Site::Object(first.object))
            }
            OutputError::Unread(items) => {
                let places = items.iter().map(unread).collect::<Vec<_>>();
                let failure = Self::new(Code::LossySave, "Unread").with("unread", places);
                match items.first() {
                    Some(first) => failure.at(Site::Place(first.location())),
                    None => failure,
                }
            }
            OutputError::Limit => Self::new(Code::ResourceLimit, "Limit"),
            OutputError::InvalidRange | OutputError::EmptySelection | OutputError::ReviewMarkup => {
                Self::argument(variant(&error))
            }
        }
    }
}

impl From<show::Error> for Failure {
    fn from(error: show::Error) -> Self {
        use show::Error::*;
        let failure = |code| Self::new(code, variant(&error));
        match error {
            Model(source) => source.into(),
            Render(source) => source.into(),
            Text(source) => source.into(),
            Pdf(source) => source.into(),
            Memory(source) => source.into(),
            UnsupportedObject(id) | MissingPoster(id) => {
                failure(Code::Unsupported).at(Site::Object(id))
            }
            TextOverflow(id) => failure(Code::LossySave).at(Site::Object(id)),
            Limit => failure(Code::ResourceLimit),
            Cancelled => failure(Code::Cancelled),
            EmptyRange | InvalidRange | InvalidLayout | InvalidResolution => {
                failure(Code::InvalidArgument)
            }
            MissingSize | UnsupportedSlide(_) => failure(Code::Unsupported),
        }
    }
}

impl From<SheetError> for Failure {
    fn from(error: SheetError) -> Self {
        use SheetError::*;
        let failure = Self::new(Code::Unsupported, variant(&error));
        match error {
            Model(source) => source.into(),
            Geometry(source) => source.into(),
            File(source) => source.into(),
            Prefix(at) => Self::new(Code::LossySave, "Prefix").at(Site::Cell(at)),
            Format(at, _) | Rule(at, _) | Quoting(at) => failure.at(Site::Cell(at)),
            HiddenSheet(id) => failure.at(Site::Object(id)),
            Text(at, source) => Self::from(source).at(Site::Cell(at)),
            Unsupported(location) => failure.at(Site::Place(location)),
            MixedVersions => Self::new(Code::InternalError, "MixedVersions"),
            InvalidArea => Self::argument("InvalidArea"),
            MissingValue(_) | BannerFormat(_) => failure,
            Limit => Self::new(Code::ResourceLimit, "Limit"),
            Cancelled => Self::cancelled(),
        }
    }
}

impl From<PageError> for Failure {
    fn from(error: PageError) -> Self {
        use PageError::*;
        let reason = variant(&error);
        match error {
            Output(source) => source.into(),
            Sheet(source) => source.into(),
            Show(source) => source.into(),
            Pdf(source) => source.into(),
            NoReplacement(fonts) => {
                let names = fonts.iter().map(|font| font.names.first().cloned());
                Self::new(Code::Unsupported, reason).with("fonts", names.collect::<Vec<_>>())
            }
            Render(source) => source.into(),
            Memory(source) => source.into(),
            Object {
                physical,
                object,
                source,
            } => source
                .map_or_else(|| Self::new(Code::Unsupported, "PageObject"), Self::from)
                .with("page", physical)
                .at(Site::Object(object)),
            InvalidPage | InvalidResolution | InvalidQuality | Transparency => {
                Self::argument(reason)
            }
            Print(_) => Self::new(Code::InternalError, reason),
            Limit => Self::new(Code::ResourceLimit, reason),
            Cancelled => Self::cancelled(),
            Io(source) => source.into(),
        }
    }
}

impl From<VisibilityError> for Failure {
    fn from(error: VisibilityError) -> Self {
        match error {
            VisibilityError::Model(source) => source.into(),
            VisibilityError::Text { target, error, .. } => match target {
                SlideOverflowTarget::Object(id) => Self::from(error).at(Site::Object(id)),
                SlideOverflowTarget::Field(kind) => {
                    Self::from(error).with("field", format!("{kind:?}"))
                }
            },
        }
    }
}

impl From<morph::Error> for Failure {
    fn from(error: morph::Error) -> Self {
        let failure = |code| Self::new(code, variant(&error));
        match error {
            morph::Error::Model(source) => source.into(),
            morph::Error::Render(source) => source.into(),
            morph::Error::Limit => failure(Code::ResourceLimit),
            morph::Error::Cancelled => failure(Code::Cancelled),
            morph::Error::UnsupportedObject(id) => failure(Code::Unsupported).at(Site::Object(id)),
            morph::Error::MissingSize => failure(Code::Unsupported),
            morph::Error::IncompatibleFrames
            | morph::Error::InvalidProgress
            | morph::Error::MissingImage(_)
            | morph::Error::InvalidImage(_) => failure(Code::InternalError),
        }
    }
}

impl From<timeline::Error> for Failure {
    fn from(error: timeline::Error) -> Self {
        match error {
            timeline::Error::Model(source) => source.into(),
            timeline::Error::Cancelled => Self::cancelled(),
            timeline::Error::Limit => Self::new(Code::ResourceLimit, "Limit"),
            timeline::Error::InvalidTime => Self::argument("InvalidTime"),
            timeline::Error::MissingSize => Self::new(Code::Unsupported, "MissingSize"),
            timeline::Error::WrongFrame | timeline::Error::InvalidPoint => {
                Self::new(Code::InternalError, variant(&error))
            }
        }
    }
}

impl From<session::Error> for Failure {
    fn from(error: session::Error) -> Self {
        match error {
            session::Error::Model(source) => source.into(),
            session::Error::Timeline(source) => source.into(),
            session::Error::Limit => Self::new(Code::ResourceLimit, "Limit"),
            _ => Self::argument(variant(&error)),
        }
    }
}

impl From<preview::Error> for Failure {
    fn from(error: preview::Error) -> Self {
        let code = match error {
            preview::Error::Cancelled => Code::Cancelled,
            preview::Error::Limit => Code::ResourceLimit,
            preview::Error::IncompatibleFrames => Code::InternalError,
            _ => Code::Unsupported,
        };
        Self::new(code, variant(&error))
    }
}

impl From<transition::PreviewError> for Failure {
    fn from(error: transition::PreviewError) -> Self {
        let code = match error {
            transition::PreviewError::Cancelled => Code::Cancelled,
            transition::PreviewError::Limit => Code::ResourceLimit,
            transition::PreviewError::IncompatibleFrames
            | transition::PreviewError::NeedsObjects
            | transition::PreviewError::Private(_) => Code::InternalError,
            transition::PreviewError::UnknownEffect => Code::Unsupported,
        };
        Self::new(code, variant(&error))
    }
}

#[cfg(test)]
mod tests {
    use eoc::model::memory::{Category, Exceeded, Quota};

    use super::*;

    #[test]
    fn a_protected_part_is_named_without_a_choice_that_does_not_help() {
        let error = |reason| {
            let restricted = ModelError::Restricted {
                object: None,
                level: Capability::ReadOnly,
                reason,
            };
            Failure::from(FileError::Model(restricted)).json()
        };
        let named = error(DiagnosticKind::ProtectedRegion);
        assert_eq!(named["code"], "ReadOnly");
        assert_eq!(named["restriction"], "ProtectedRegion");
        assert_eq!(named["choices"], json!([]));
        let other = error(DiagnosticKind::SignedDocument);
        assert_eq!(other["choices"], json!(["choose_new_file"]));
    }

    #[test]
    fn a_memory_limit_keeps_its_code_and_numbers_through_every_layer() {
        let limit = MemoryError::Limit(Exceeded {
            quota: Quota::Process,
            category: Category::Model,
            limit: 10,
            before: 8,
            after: 12,
        });
        for failure in [
            Failure::from(limit),
            ModelError::Memory(limit).into(),
            LayoutError::Memory(limit).into(),
            ImageError::Memory(limit).into(),
            RenderError::Memory(limit).into(),
            FileError::Memory(limit).into(),
            show::Error::Memory(limit).into(),
            PageError::Memory(limit).into(),
        ] {
            let error = failure.json();
            assert_eq!(error["code"], "ResourceLimit");
            assert_eq!(
                (&error["limit"], &error["needed"]),
                (&json!(10), &json!(12))
            );
        }
    }
}
