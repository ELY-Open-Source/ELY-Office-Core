use std::any::Any;
use std::cell::RefCell;
use std::fmt::Debug;
use std::mem;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ::eoc_worker::KeepError;
use eoc::model::{FormatLoss, ModelError, ObjectId, TableError, memory::MemoryError};
use eoc::recovery;
use eoc::render::{ImageError, RenderError};
use eoc::storage::{SaveError, TargetError};
use eoc::table::{calculation, pivot};
use eoc::text::LayoutError;
use eoc::{AutosaveError, FileError, TypesetError};

use crate::abi::*;

thread_local! {
    static LAST: RefCell<Option<Failure>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub(crate) status: eoc_status,
    pub(crate) commit: u32,
    key: String,
    edit: u32,
    object: u64,
    row: u32,
    column: u32,
    expected: u64,
    actual: u64,
}

impl Failure {
    pub(crate) fn new(status: eoc_status, key: impl Into<String>) -> Self {
        Self {
            status,
            commit: EOC_COMMIT_NONE,
            key: key.into(),
            edit: EOC_NO_INDEX,
            object: 0,
            row: 0,
            column: 0,
            expected: 0,
            actual: 0,
        }
    }

    pub(crate) fn argument(key: &str) -> Self {
        Self::new(EOC_INVALID_ARGUMENT, key)
    }

    pub(crate) fn handle() -> Self {
        Self::new(EOC_INVALID_HANDLE, "abi.handle")
    }

    pub(crate) fn internal(key: &str) -> Self {
        Self::new(EOC_INTERNAL_ERROR, key)
    }

    /// The same from a document of this process and from a worker.
    fn format_loss(loss: FormatLoss) -> Self {
        let name = named("model.format_loss", &loss.name());
        Self::new(EOC_UNSUPPORTED, name)
    }

    pub(crate) fn pending() -> Self {
        Self::new(EOC_PENDING, "")
    }

    pub(crate) fn memory(_: std::collections::TryReserveError) -> Self {
        Self::new(EOC_RESOURCE_LIMIT, "abi.memory")
    }

    /// The lock was held by a call that panicked.
    pub(crate) fn poisoned<T>(_: T) -> Self {
        Self::internal("abi.interrupted")
    }

    pub(crate) fn unknown(key: &str) -> Self {
        Self {
            commit: EOC_COMMIT_MAYBE,
            ..Self::new(EOC_COMMIT_UNKNOWN, key)
        }
    }

    pub(crate) fn versions(self, expected: u64, actual: u64) -> Self {
        Self {
            expected,
            actual,
            ..self
        }
    }

    pub(crate) fn edit(self, index: usize) -> Self {
        Self {
            edit: index as u32,
            ..self
        }
    }

    fn at(self, object: ObjectId, row: u32, column: u32) -> Self {
        Self {
            object: object.value(),
            row,
            column,
            ..self
        }
    }

    /// The place an operation was meant for, unless the error names a closer one.
    pub(crate) fn near(self, object: ObjectId, row: u32, column: u32) -> Self {
        if self.object == 0 {
            return self.at(object, row, column);
        }
        self
    }

    pub(crate) fn record(self) -> eoc_status {
        let status = self.status;
        if status != EOC_PENDING && LAST.try_with(|last| last.replace(Some(self))).is_err() {
            eprintln!("stage=ffi_error thread=ending status={status}");
        }
        status
    }

    pub(crate) fn describe(&self) -> eoc_error {
        let mut key = [0; 64];
        let length = self.key.len().min(key.len());
        for (to, &from) in key.iter_mut().zip(&self.key.as_bytes()[..length]) {
            *to = from as c_char;
        }
        let retryable = matches!(
            self.status,
            EOC_STALE_REVISION | EOC_RESOURCE_LIMIT | EOC_IO_ERROR | EOC_CANCELLED
        );
        eoc_error {
            status: self.status,
            commit: self.commit,
            retryable: retryable.into(),
            edit_index: self.edit,
            object: self.object,
            row: self.row,
            column: self.column,
            key_length: length as u32,
            key,
            expected: self.expected,
            actual: self.actual,
            ..no_error()
        }
    }
}

pub(crate) fn no_error() -> eoc_error {
    eoc_error {
        size: 0,
        version: 0,
        status: EOC_OK,
        commit: EOC_COMMIT_NONE,
        retryable: 0,
        edit_index: EOC_NO_INDEX,
        object: 0,
        row: 0,
        column: 0,
        key_length: 0,
        reserved: 0,
        key: [0; 64],
        expected: 0,
        actual: 0,
    }
}

pub(crate) fn last() -> eoc_error {
    LAST.with_borrow(|last| last.as_ref().map_or_else(no_error, Failure::describe))
}

/// Run `work` and return its panic payload as `None`. Dropping a payload could panic again.
pub(crate) fn contain<R>(work: impl FnOnce() -> R) -> Option<R> {
    catch_unwind(AssertUnwindSafe(work))
        .map_err(|payload: Box<dyn Any + Send>| mem::forget(payload))
        .ok()
}

/// The body of every exported function that can fail.
pub(crate) fn guard(work: impl FnOnce() -> Result<(), Failure>) -> eoc_status {
    match contain(|| work().map_or_else(Failure::record, |()| EOC_OK)) {
        Some(status) => status,
        None => contain(|| Failure::internal("abi.panic").record()).unwrap_or(EOC_INTERNAL_ERROR),
    }
}

/// The variant name of an error, as `area.variant_name`.
fn key(area: &str, error: &impl Debug) -> String {
    named(area, &format!("{error:?}"))
}

fn named(area: &str, variant: &str) -> String {
    let mut name = format!("{area}.");
    for (index, letter) in variant
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .enumerate()
    {
        if letter.is_ascii_uppercase() && index > 0 {
            name.push('_');
        }
        name.push(letter.to_ascii_lowercase());
    }
    name
}

impl From<MemoryError> for Failure {
    fn from(error: MemoryError) -> Self {
        let status = match error {
            MemoryError::InvalidLimits => EOC_INVALID_ARGUMENT,
            _ => EOC_RESOURCE_LIMIT,
        };
        let failure = Self::new(status, key("memory", &error));
        match error {
            MemoryError::Limit(exceeded) => failure.versions(exceeded.limit, exceeded.after),
            _ => failure,
        }
    }
}

impl From<ModelError> for Failure {
    fn from(error: ModelError) -> Self {
        use ModelError as E;
        let status = match error {
            E::Memory(error) => return error.into(),
            E::IdExhausted | E::VersionExhausted | E::ResourceLimit => EOC_RESOURCE_LIMIT,
            E::Cancelled => EOC_CANCELLED,
            E::InternalError => EOC_INTERNAL_ERROR,
            E::WrongDocument => EOC_INVALID_HANDLE,
            E::ReadOnly | E::Restricted { .. } => EOC_READ_ONLY,
            E::StaleRevision { .. }
            | E::StaleCalculation { .. }
            | E::StaleExternal { .. }
            | E::StaleComposition => EOC_STALE_REVISION,
            E::UnconfirmedCell(_) => EOC_CALCULATION_FAILED,
            E::FormatLoss { loss, place } => {
                let failure = Self::format_loss(loss);
                // The row is the place among the drawings of a worksheet and the column the series.
                let [row, column] =
                    [place.drawing, place.series].map(|n| n.unwrap_or(EOC_NO_INDEX));
                return match place.object {
                    Some(object) => failure.at(object, row, column),
                    None => failure,
                };
            }
            E::NothingToUndo
            | E::NothingToRedo
            | E::NameConflict
            | E::StyleConflict(_)
            | E::CommentInUse(_)
            | E::CustomShowInUse(_)
            | E::SlideInUse { .. }
            | E::SheetInUse(_)
            | E::ChartInUse { .. }
            | E::StyleInUse(_)
            | E::ObjectInUse { .. }
            | E::CellContent(_)
            | E::LastSheet
            | E::LastSlide => EOC_CONFLICT,
            _ => EOC_INVALID_ARGUMENT,
        };
        let failure = Self::new(status, key("model", &error));
        match error {
            E::StaleRevision { expected, actual }
            | E::StaleCalculation { expected, actual }
            | E::StaleExternal { expected, actual } => failure.versions(expected, actual),
            E::UnconfirmedCell(cell)
            | E::InvalidCell(cell)
            | E::CellContent(cell)
            | E::DuplicateCell(cell)
            | E::InvalidNumber(cell) => failure.at(cell.table, cell.row, cell.column),
            E::InvalidRange(range) => failure.at(range.table, range.first_row, range.first_column),
            // As for a chart loss, the row is the place among the drawings.
            E::ChartInUse { sheet, drawing } => {
                failure.at(sheet, u32::try_from(drawing).unwrap_or(EOC_NO_INDEX), 0)
            }
            E::MissingObject(id)
            | E::SheetInUse(id)
            | E::CustomShowInUse(id)
            | E::SelfReference(id) => failure.at(id, 0, 0),
            E::Restricted {
                object: Some(id), ..
            }
            | E::SlideInUse { source: id, .. }
            | E::ObjectInUse { source: id, .. } => failure.at(id, 0, 0),
            E::InvalidPosition { index, len } => failure.versions(len as u64, index as u64),
            _ => failure,
        }
    }
}

impl From<TableError> for Failure {
    fn from(error: TableError) -> Self {
        let status = match error {
            TableError::ResourceLimit | TableError::NestingLimit => EOC_RESOURCE_LIMIT,
            TableError::ContentLoss { .. } => EOC_CONFLICT,
            _ => EOC_INVALID_ARGUMENT,
        };
        Self::new(status, key("table", &error))
    }
}

impl From<ImageError> for Failure {
    fn from(error: ImageError) -> Self {
        let status = match error {
            ImageError::Font(error) => return error.into(),
            ImageError::Memory(error) => return error.into(),
            ImageError::Unsupported | ImageError::ExternalContent => EOC_UNSUPPORTED,
            ImageError::ResourceLimit => EOC_RESOURCE_LIMIT,
            ImageError::InvalidPage => EOC_INVALID_ARGUMENT,
            _ => EOC_CORRUPT,
        };
        Self::new(status, key("image", &error))
    }
}

impl From<LayoutError> for Failure {
    fn from(error: LayoutError) -> Self {
        let status = match error {
            LayoutError::Memory(error) => return error.into(),
            LayoutError::Io(_) => EOC_IO_ERROR,
            LayoutError::ResourceLimit => EOC_RESOURCE_LIMIT,
            LayoutError::MissingFont => EOC_UNSUPPORTED,
            LayoutError::FontChanged => EOC_CONFLICT,
            LayoutError::InvalidFont => EOC_CORRUPT,
            _ => EOC_INVALID_ARGUMENT,
        };
        Self::new(status, key("layout", &error))
    }
}

impl From<RenderError> for Failure {
    fn from(error: RenderError) -> Self {
        let status = match error {
            RenderError::Model(error) => return error.into(),
            RenderError::Image(error) => return error.into(),
            RenderError::Layout(error) => return error.into(),
            RenderError::Memory(error) => return error.into(),
            RenderError::StaleFrame => EOC_STALE_REVISION,
            RenderError::ResourceLimit => EOC_RESOURCE_LIMIT,
            RenderError::UnsupportedGlyph(_) | RenderError::UnsupportedObject(_) => EOC_UNSUPPORTED,
            _ => EOC_INVALID_ARGUMENT,
        };
        let failure = Self::new(status, key("render", &error));
        match error {
            RenderError::UnsupportedObject(id) => failure.at(id, 0, 0),
            _ => failure,
        }
    }
}

impl From<TypesetError> for Failure {
    fn from(error: TypesetError) -> Self {
        match error {
            TypesetError::Model(error) => error.into(),
            TypesetError::File(error) => error.into(),
            TypesetError::Layout(error) => error.into(),
            TypesetError::Render(error) => error.into(),
        }
    }
}

impl From<FileError> for Failure {
    fn from(error: FileError) -> Self {
        use FileError as E;
        let status = match error {
            E::Model(error) => return error.into(),
            E::Table(error) => return error.into(),
            E::Image(error) => return error.into(),
            E::Memory(error) => return error.into(),
            E::Cancelled => EOC_CANCELLED,
            E::CredentialRequired => EOC_PASSWORD_REQUIRED,
            E::InvalidCredential => EOC_INVALID_PASSWORD,
            E::ProtectionRequired => EOC_PROTECTION_UNAVAILABLE,
            E::Integrity
            | E::InvalidXml
            | E::InvalidPackage
            | E::InvalidShowComment
            | E::InvalidSlideIndex => EOC_CORRUPT,
            E::Unsupported | E::UnsupportedTransition(_) | E::UnsupportedAnimation(_) => {
                EOC_UNSUPPORTED
            }
            E::UnsupportedPermission { option, .. } => {
                let key = format!("{}.{option}", key("file", &error));
                return Self::new(EOC_LOSSY_SAVE, key);
            }
            E::Unrepresentable | E::ConfirmationRequired => EOC_LOSSY_SAVE,
            E::Limit | E::ShowCommentLimit => EOC_RESOURCE_LIMIT,
            E::ReadOnly | E::NeedsNewFile => EOC_READ_ONLY,
            E::SourceChanged | E::ShowCommentConflict | E::StaleLoad | E::Incomplete => {
                EOC_CONFLICT
            }
            E::InvalidRange | E::InvalidTextCell { .. } => EOC_INVALID_ARGUMENT,
            E::Io(_) => EOC_IO_ERROR,
            _ => EOC_INTERNAL_ERROR,
        };
        Self::new(status, key("file", &error))
    }
}

impl From<calculation::Error> for Failure {
    fn from(error: calculation::Error) -> Self {
        use calculation::Error as E;
        let status = match &error {
            E::Model(error) => return (*error).into(),
            E::Cancelled => EOC_CANCELLED,
            E::InvalidSettings => EOC_INVALID_ARGUMENT,
            E::UnstableSpill => EOC_CALCULATION_FAILED,
            E::Thread(_) => EOC_RESOURCE_LIMIT,
            _ => EOC_INTERNAL_ERROR,
        };
        Self::new(status, key("calculation", &error))
    }
}

impl From<pivot::Error> for Failure {
    fn from(error: pivot::Error) -> Self {
        use pivot::Error as E;
        let status = match error {
            E::Model(error) => return error.into(),
            E::Table(error) => return error.into(),
            E::CacheUnavailable | E::Kept { .. } => EOC_UNSUPPORTED,
            _ => EOC_CONFLICT,
        };
        let failure = Self::new(status, key("pivot", &error));
        match error {
            E::Missing(at)
            | E::Kept { anchor: at, .. }
            | E::MissingSource(at)
            | E::Conflict(at)
            | E::InvalidHeader(at)
            | E::HeaderChanged(at) => failure.at(at.table, at.row, at.column),
            _ => failure,
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::new(EOC_IO_ERROR, key("io", &error.kind()))
    }
}

impl From<::eoc_worker::Error> for Failure {
    fn from(error: ::eoc_worker::Error) -> Self {
        use ::eoc_worker::Error as E;
        let name = key("worker", &error);
        let status = match error {
            E::CommitUnknown => return Self::unknown(&name),
            E::VersionMismatch { expected, actual } => {
                return Self::new(EOC_VERSION_MISMATCH, name)
                    .versions(expected.build, actual.build);
            }
            E::Exit(code) => {
                return Self::new(EOC_INTERNAL_ERROR, name)
                    .versions(0, code.map_or(0, |code| u64::from(code.cast_unsigned())));
            }
            E::Io(_) | E::Timeout => EOC_IO_ERROR,
            E::Corrupt => EOC_CORRUPT,
            E::Unsupported | E::NotIsolated => EOC_UNSUPPORTED,
            E::Unauthorized | E::InvalidHandle => EOC_INVALID_HANDLE,
            E::StaleRevision => EOC_STALE_REVISION,
            E::Conflict | E::InterfaceThread => EOC_CONFLICT,
            E::ResourceLimit => EOC_RESOURCE_LIMIT,
            E::PasswordRequired => EOC_PASSWORD_REQUIRED,
            E::InvalidPassword => EOC_INVALID_PASSWORD,
            E::ProtectionUnavailable => EOC_PROTECTION_UNAVAILABLE,
            E::ReadOnly => EOC_READ_ONLY,
            E::CalculationFailed => EOC_CALCULATION_FAILED,
            E::LossySave => EOC_LOSSY_SAVE,
            E::Cancelled => EOC_CANCELLED,
            E::DeviceLost => EOC_DEVICE_LOST,
            E::Random(_) | E::InternalError => EOC_INTERNAL_ERROR,
        };
        Self::new(status, name)
    }
}

impl From<TargetError> for Failure {
    fn from(error: TargetError) -> Self {
        let status = match error {
            TargetError::Io(kind) => return std::io::Error::from(kind).into(),
            TargetError::InvalidName | TargetError::NotAFile => EOC_INVALID_ARGUMENT,
            TargetError::Exists => EOC_CONFLICT,
            TargetError::CloudPlaceholder => EOC_UNSUPPORTED,
        };
        Self::new(status, key("target", &error))
    }
}

impl From<SaveError> for Failure {
    fn from(error: SaveError) -> Self {
        let status = match &error {
            SaveError::File(error) => return (*error).into(),
            SaveError::Conflict(reason) => return Self::new(EOC_CONFLICT, key("conflict", reason)),
            SaveError::Workbook(_) => EOC_CALCULATION_FAILED,
            SaveError::AlreadyOpen(_) => EOC_CONFLICT,
            SaveError::WrongTarget
            | SaveError::WrongPurpose
            | SaveError::ExtensionConflict { .. } => EOC_INVALID_ARGUMENT,
            SaveError::Cancelled => EOC_CANCELLED,
            SaveError::RandomUnavailable => EOC_INTERNAL_ERROR,
        };
        Self::new(status, key("save", &error))
    }
}

impl From<recovery::Error> for Failure {
    fn from(error: recovery::Error) -> Self {
        use recovery::Error as E;
        let status = match error {
            E::File(error) => return error.into(),
            E::Io { kind, .. } => return std::io::Error::from(kind).into(),
            E::Unsaved { revision } => {
                return Self::new(EOC_UNSAVED, "recovery.unsaved").versions(0, revision);
            }
            E::Unavailable(_) => EOC_PROTECTION_UNAVAILABLE,
            E::Fault(_) | E::NothingToRecover => EOC_CORRUPT,
            E::Cancelled => EOC_CANCELLED,
            E::InUse => EOC_CONFLICT,
            E::Superseded { .. } => EOC_STALE_REVISION,
            E::Capacity { needed, limit } => {
                return Self::new(EOC_RESOURCE_LIMIT, "recovery.capacity").versions(limit, needed);
            }
            E::WrongDocument | E::Closed | E::UnknownSave | E::InternalError => EOC_INTERNAL_ERROR,
        };
        Self::new(status, key("recovery", &error))
    }
}

impl From<AutosaveError> for Failure {
    fn from(error: AutosaveError) -> Self {
        use AutosaveError as E;
        let status = match &error {
            E::Model(error) => return (*error).into(),
            E::InvalidInterval => EOC_INVALID_ARGUMENT,
            E::NotEligible(_) | E::Paused(_) => EOC_CONFLICT,
            _ => EOC_INTERNAL_ERROR,
        };
        Self::new(status, key("autosave", &error))
    }
}

impl From<KeepError> for Failure {
    fn from(error: KeepError) -> Self {
        match error {
            KeepError::Worker(error) => error.into(),
            KeepError::Target(error) => error.into(),
            KeepError::Save(error) => error.into(),
            KeepError::Recovery(error) => error.into(),
            KeepError::Schedule(error) => error.into(),
            KeepError::Io(kind) => std::io::Error::from(kind).into(),
            KeepError::Unsettled(_) => Self::unknown("save.unsettled"),
            KeepError::UnknownSave => Self::internal("save.unknown"),
            KeepError::Refused(refused) => {
                let step = refused.subject.step.and_then(|step| step.try_into().ok());
                let loss = refused.subject.loss;
                let failure = match loss {
                    Some(loss) => Self::format_loss(loss),
                    None => ::eoc_worker::Error::from(KeepError::Refused(refused)).into(),
                };
                match step {
                    Some(step) => failure.edit(step),
                    None => failure,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use eoc::model::memory::{Category, Exceeded, Quota};

    use super::*;

    #[test]
    fn panics_stay_inside_and_are_recorded() {
        assert_eq!(guard(|| panic!("test")), EOC_INTERNAL_ERROR);
        let error = last();
        assert_eq!(error.status, EOC_INTERNAL_ERROR);
        assert_eq!(error.commit, EOC_COMMIT_NONE);
        assert_eq!(error.key_length, 9);
        assert_eq!(guard(|| Ok(())), EOC_OK);
        assert_eq!(last().status, EOC_INTERNAL_ERROR);
        assert_eq!(guard(|| Err(Failure::pending())), EOC_PENDING);
        assert_eq!(last().status, EOC_INTERNAL_ERROR);
    }

    #[test]
    fn a_lost_setting_of_a_chart_keeps_its_name_its_object_and_its_series() {
        let object = eoc::model::Object::Paragraph("a".into());
        let object = eoc::model::Model::default().insert(object).unwrap();
        let loss = eoc::model::ChartLoss {
            series: Some(1),
            detail: eoc::model::ChartDetail::HiddenSeries,
        };
        let failure = Failure::from(FileError::Model(ModelError::chart_loss(object, None, loss)));
        assert_eq!(failure.key, "model.format_loss.chart_hidden_series");
        assert_eq!(failure.status, EOC_UNSUPPORTED);
        assert_ne!(failure.object, 0);
        assert_eq!((failure.row, failure.column), (EOC_NO_INDEX, 1));
        let failure = Failure::from(ModelError::ChartInUse {
            sheet: object,
            drawing: 2,
        });
        assert_eq!(failure.key, "model.chart_in_use");
        assert_eq!((failure.status, failure.row), (EOC_CONFLICT, 2));
        assert_eq!(failure.object, object.value());
    }

    #[test]
    fn keys_follow_the_variant_and_keep_both_versions() {
        let failure = Failure::from(FileError::Model(ModelError::StaleRevision {
            expected: 3,
            actual: 5,
        }));
        assert_eq!(failure.key, "model.stale_revision");
        let error = failure.describe();
        assert_eq!(
            (error.status, error.retryable, error.expected, error.actual),
            (EOC_STALE_REVISION, 1, 3, 5)
        );
        assert_eq!(
            Failure::from(FileError::CredentialRequired).key,
            "file.credential_required"
        );
        let limit = MemoryError::Limit(Exceeded {
            quota: Quota::Process,
            category: Category::Model,
            limit: 10,
            before: 8,
            after: 12,
        });
        for failure in [
            Failure::from(limit),
            FileError::Model(ModelError::Memory(limit)).into(),
        ] {
            assert_eq!(failure.key, "memory.limit");
            let error = failure.describe();
            assert_eq!(
                (error.status, error.expected, error.actual),
                (EOC_RESOURCE_LIMIT, 10, 12)
            );
        }
        let locked = Failure::from(::eoc_worker::Error::ReadOnly);
        assert_eq!(
            (locked.status, locked.key.as_str()),
            (EOC_READ_ONLY, "worker.read_only")
        );
        let unknown = Failure::from(::eoc_worker::Error::CommitUnknown);
        assert_eq!(
            (unknown.status, unknown.commit),
            (EOC_COMMIT_UNKNOWN, EOC_COMMIT_MAYBE)
        );
    }
}
