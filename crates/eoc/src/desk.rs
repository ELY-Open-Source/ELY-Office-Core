//! The views and edits of one document by number, the same in the host's process and in a worker.

mod areas;
mod clipboard;
mod compose;
pub mod form;
mod operation;
mod query;
mod row;
mod screen;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_io::clipboard::{read_html, read_rtf};

use crate::doc::{Pagination, PrintOptions, ReviewView};
use crate::model::tasks::Watch;
use crate::model::{
    BatchEdit, CellAddress, ChangeSet, Document, DocumentId, Format, ModelError, ObjectId,
    ReviewDecision, RevisionId, SlideId, Snapshot, StyleId, Version,
};
use crate::recovery::{Rebuilt, RecordedSelection};
use crate::render::{DevicePoint, DeviceRect, Layout, Rect, RenderError, Viewport};
use crate::table::calculation::{self, Calculator};
use crate::table::eval::Context;
use crate::table::format::{Culture, Locale};
use crate::table::pivot;
use crate::text::{ChartWord, Fonts, LayoutError};
use crate::{
    Action, ActionState, CompositionId, DeleteDirection, DisabledReason, DropAction, EditTarget,
    FileError, FindError, FindScope, Movement, Position, Search, SearchError, SearchOptions,
    SelectMode, Session, TextRange, View,
};

pub use clipboard::{ClipHtml, ClipRtf, Clipboard, CopyReport};
pub use operation::{Figure, Operation, Selected};
pub use row::Quad;
pub use screen::{Geometry, Hit, PAGE_GAP_EMU};
use screen::{Seat, Shown};

pub use crate::table::calculation::Command as Scope;
pub use query::{Answer, Info, ObjectInfo, ObjectKind, PageCount, Query, Question, SlideInfo};

/// Views one document may have at a time.
pub const MAX_VIEWS: usize = 8;
/// Changed items or selected places an update names itself. A query returns longer lists.
pub const UPDATE_ITEMS: usize = 512;
/// Bytes of field names and their lengths that an update holds, so that it stays one message.
const NAME_BYTES: usize = 2 * 1024;
/// Cells one formula may read and one array may hold.
const CALCULATION_CELLS: usize = 16 * 1024 * 1024;
/// Composition text an update repeats. A query returns longer text.
const UPDATE_TEXT: usize = 4096;

/// The numbers of one document version.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Revision {
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
}

impl From<Version> for Revision {
    fn from(version: Version) -> Self {
        let Version {
            document: _,
            revision,
            calculation,
            external,
        } = version;
        Self {
            revision,
            calculation,
            external,
        }
    }
}

/// The calculation and linked-book versions a write was derived from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Inputs {
    pub calculation: u64,
    pub external: u64,
}

/// What a request was derived from. Without `inputs` it holds for every calculation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Basis {
    pub revision: u64,
    pub inputs: Option<Inputs>,
}

impl From<Revision> for Basis {
    fn from(read: Revision) -> Self {
        Self {
            revision: read.revision,
            inputs: Some(Inputs {
                calculation: read.calculation,
                external: read.external,
            }),
        }
    }
}

impl Basis {
    pub fn revision(revision: u64) -> Self {
        Self {
            revision,
            inputs: None,
        }
    }

    fn version(self, current: Version) -> Version {
        Version {
            document: current.document,
            revision: self.revision,
            calculation: self.inputs.map_or(current.calculation, |i| i.calculation),
            external: self.inputs.map_or(current.external, |i| i.external),
        }
    }
}

/// A change of [`Command::Track`]. Byte ranges refer to the text before it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrackedEdit {
    Text {
        object: ObjectId,
        bytes: std::ops::Range<usize>,
        text: String,
    },
    Format {
        object: ObjectId,
        bytes: std::ops::Range<usize>,
        format: Format,
    },
    Move {
        object: ObjectId,
        bytes: std::ops::Range<usize>,
        to: ObjectId,
        at: usize,
    },
}

/// One change of a [`Command::Batch`], relative to the version the request names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Edit {
    Text {
        target: EditTarget,
        bytes: std::ops::Range<usize>,
        value: String,
    },
    Style {
        target: EditTarget,
        style: Option<StyleId>,
    },
}

impl Edit {
    fn borrow(&self) -> BatchEdit<'_> {
        match self {
            Self::Text {
                target,
                bytes,
                value,
            } => BatchEdit::Text {
                target: *target,
                bytes: bytes.clone(),
                value,
            },
            Self::Style { target, style } => BatchEdit::Style {
                target: *target,
                style: *style,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchFor {
    pub pattern: String,
    pub options: SearchOptions,
    pub scope: FindScope,
}

/// Everything that changes a view or the document. Commands run in the order they were given.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Adds a view under the number the request names.
    AttachView(Layout),
    DetachView,
    SetLayout(Layout),
    SetViewport(Viewport),
    ZoomAt {
        zoom: f64,
        anchor: DevicePoint,
    },
    Reveal(Rect),
    SetFocused(bool),
    ShowSheet(ObjectId),
    ShowSlide(SlideId),
    /// How this view shows tracked changes.
    SetReview(ReviewView),
    /// The text of date fields in headers and footers, in the host's own format.
    SetDate(String),
    /// Selects the text, cell or object under a device pixel of the window.
    SelectPoint {
        point: DevicePoint,
        mode: SelectMode,
    },
    SelectTargets(Vec<EditTarget>),
    SelectTarget {
        target: EditTarget,
        mode: SelectMode,
    },
    SelectText {
        target: EditTarget,
        at: Position,
        mode: SelectMode,
    },
    MoveCaret {
        movement: Movement,
        extend: bool,
    },
    GoBack,
    BeginComposition,
    UpdateComposition {
        id: CompositionId,
        preedit: String,
        /// The input method's caret, in UTF-8 bytes of `preedit`.
        caret: usize,
    },
    CancelComposition(CompositionId),
    CommitComposition {
        id: CompositionId,
        text: String,
    },
    /// Consecutive insertions at one caret share an undo step.
    Type(String),
    Paste(Vec<String>),
    Delete(DeleteDirection),
    DropText {
        to: EditTarget,
        at: Position,
        action: DropAction,
    },
    Batch(Vec<Edit>),
    /// One revision and one undo step. Each operation sees the result of those before it.
    Transaction(Vec<Operation>),
    /// Holds the selection as a clip for every document of the session.
    Copy,
    /// Like `Copy`. The content stays until `FinishCut`.
    Cut,
    /// The host has stored the cut content. A document changed since then keeps it.
    FinishCut(u64),
    /// The host could not store it, so nothing is removed.
    AbandonCut(u64),
    /// Holds a clip from another process as the clip of this session. See [`Query::ClipPackage`].
    HoldClip(Vec<u8>),
    /// Holds what another program put on the system clipboard. If it shows nothing, the update
    /// names no clip and the clip before it stays.
    HoldHtml {
        text: String,
        /// The bytes of the text that hold the content, if the program named them.
        fragment: Option<Range<usize>>,
        /// How numbers and dates are written where the program gives only what it shows.
        locale: Locale,
        /// The year of a date without one.
        year: i32,
    },
    HoldRtf(Vec<u8>),
    /// The address by which other workbooks can link to this one, as an encoded URI. It is not
    /// stored and goes along with copied cells whose formulas read other sheets.
    SetAddress(Option<String>),
    /// Words that this library writes or shows in the user's language. It invents none itself.
    SetWords(Words),
    /// Pastes a clip at the selection as one undo step.
    PasteClip(u64),
    /// Calculates formulas and confirms their results. Everything else stays as it is.
    /// The date and the seed come from the host, so the same request gives the same results.
    Calculate {
        scope: Scope,
        /// Serial date and fractional day in the workbook's date system.
        now: f64,
        seed: u64,
    },
    /// Reads the source of the pivot table that shows this cell again, for every report on the same
    /// records. As in Excel, fields whose columns are gone leave the reports; the update names them.
    RefreshPivot(CellAddress),
    /// Accepts or rejects these revisions as one step, or all of them without a list.
    Review {
        revisions: Option<Vec<RevisionId>>,
        decision: ReviewDecision,
    },
    /// Edits a paragraph and records the change, so that it can be accepted or rejected later.
    Track {
        edit: TrackedEdit,
        author: String,
        created_unix_ms: Option<i64>,
    },
    Undo,
    Redo,
    ReplaceAll {
        search: SearchFor,
        replacement: String,
    },
    PaintFormat {
        source: EditTarget,
        targets: Vec<EditTarget>,
    },
    ApplyStyle {
        style: Option<StyleId>,
        targets: Vec<EditTarget>,
    },
}

impl Command {
    /// Whether the command can commit a new document version.
    pub fn edits(&self) -> bool {
        matches!(
            self,
            Self::CommitComposition { .. }
                | Self::Type(_)
                | Self::Paste(_)
                | Self::Delete(_)
                | Self::DropText { .. }
                | Self::FinishCut(_)
                | Self::PasteClip(_)
                | Self::Batch(_)
                | Self::Transaction(_)
                | Self::RefreshPivot(_)
                | Self::Review { .. }
                | Self::Track { .. }
                | Self::Undo
                | Self::Redo
                | Self::ReplaceAll { .. }
                | Self::PaintFormat { .. }
                | Self::ApplyStyle { .. }
        )
    }

    /// These describe the window only, so they hold for every document version.
    fn ignores_basis(&self) -> bool {
        matches!(
            self,
            Self::AttachView(_)
                | Self::DetachView
                | Self::SetLayout(_)
                | Self::SetViewport(_)
                | Self::ZoomAt { .. }
                | Self::Reveal(_)
                | Self::SetFocused(_)
                | Self::ShowSheet(_)
                | Self::ShowSlide(_)
                | Self::SetReview(_)
                | Self::SetDate(_)
                | Self::AbandonCut(_)
                | Self::HoldClip(_)
                | Self::HoldHtml { .. }
                | Self::HoldRtf(_)
                | Self::SetAddress(_)
                | Self::SetWords(_)
                | Self::CancelComposition(_)
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub basis: Basis,
    /// Required by commands that act on a view. For others it selects the view to report.
    pub view: Option<u64>,
    pub command: Command,
}

/// Whether a host should offer an action. Causes of a failure stay in the diagnostic log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    Available,
    Disabled(DisabledReason),
    Mixed,
    ReadOnly,
    Failed,
}

impl From<ActionState> for Availability {
    fn from(state: ActionState) -> Self {
        match state {
            ActionState::Available => Self::Available,
            ActionState::Disabled(reason) => Self::Disabled(reason),
            ActionState::Mixed => Self::Mixed,
            ActionState::ReadOnly => Self::ReadOnly,
            ActionState::Failed(error) => {
                eprintln!("stage=action_state error={error:?}");
                Self::Failed
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Composing {
    pub id: CompositionId,
    pub preedit: String,
}

/// What a host can observe about one view at one document version.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewReport {
    pub view: u64,
    pub version: Revision,
    pub layout: Layout,
    pub viewport: Option<Viewport>,
    pub focused: bool,
    pub targets: Vec<EditTarget>,
    /// Each range ends at its caret. An empty range is a bare caret.
    pub ranges: Vec<TextRange>,
    pub composition: Option<Composing>,
    pub can_go_back: bool,
}

/// The result of one command, complete enough to redraw without another question.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: Revision,
    /// Empty when only a view changed. `None` when [`Query::Changes`] has to list them.
    pub changes: Option<ChangeSet>,
    pub actions: Vec<(Action, Availability)>,
    /// `None` without a view, or when [`Query::View`] has to describe it.
    pub view: Option<ViewReport>,
    /// The device pixels of the view's last picture that this and earlier commands outdated.
    /// `None` when all of it has to be drawn again, or without a view.
    pub areas: Option<Vec<DeviceRect>>,
    pub replaced: u64,
    /// The clip of a copy or a cut.
    pub copied: Option<CopyReport>,
    /// Pictures, conditional formats and validations of a paste that this document cannot keep.
    pub left_out: usize,
    /// Tracked changes of the copied text that a paste did not bring along.
    pub lost_changes: u32,
    /// Conditional formats and validations that a move changed without a word, as Excel does: they
    /// read other cells on their new sheet, or ended under the validation of their new place.
    pub changed_rules: usize,
    pub calculated: Option<CalculationReport>,
    /// Fields that a refresh took out of pivot tables, for the host to tell its user.
    pub lost_fields: LostFields,
}

/// The names of fields that left, in the order of the source.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LostFields {
    pub names: Vec<String>,
    /// How many more there are than an update has room for.
    pub more: usize,
}

impl LostFields {
    fn of(lost: &[pivot::LostField]) -> Self {
        let all = pivot::lost_names(lost);
        let mut left = NAME_BYTES;
        let fits = |name: &&&str| {
            let rest = left.checked_sub(name.len() + size_of::<u64>());
            left = rest.unwrap_or(left);
            rest.is_some()
        };
        let names: Vec<_> = all.iter().take(UPDATE_ITEMS).take_while(fits).collect();
        Self {
            more: all.len() - names.len(),
            names: names.into_iter().map(|name| (*name).to_owned()).collect(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Words {
    /// The title of a chart that has none of its own.
    pub chart_title: String,
    /// The same for the title of an axis.
    pub axis_title: String,
    /// The legend of a waterfall chart.
    pub increase: String,
    pub decrease: String,
    pub total: String,
    /// The name of a picture, before its number.
    pub picture: String,
}

/// Formulas by what a calculation found for them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CalculationReport {
    pub evaluated: usize,
    /// Syntax, an unknown function, a limit, or an input that has no result itself.
    pub failed: usize,
    pub cycles: usize,
    /// Still to be calculated, because the scope left them out.
    pub pending: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    Model(ModelError),
    File(FileError),
    Render(RenderError),
    InvalidPattern,
    MissingView,
    ViewInUse,
    /// The clip was replaced by a later copy, or its cut has ended.
    MissingClip,
    /// The calculation could not run or found no stable result.
    Calculation,
    Pivot(pivot::Error),
}

/// The part of the document an operation was meant for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Site {
    Object(ObjectId),
    Slide(SlideId),
    Cell(CellAddress),
}

impl From<EditTarget> for Site {
    fn from(target: EditTarget) -> Self {
        match target {
            EditTarget::Object(id) => Self::Object(id),
            EditTarget::Cell(at) => Self::Cell(at),
        }
    }
}

/// Nothing was changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused {
    pub cause: Cause,
    /// The operation of a transaction that failed.
    pub step: Option<usize>,
    pub site: Option<Site>,
}

impl From<Cause> for Refused {
    fn from(cause: Cause) -> Self {
        Self {
            cause,
            step: None,
            site: None,
        }
    }
}

impl From<ModelError> for Cause {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<ModelError> for Refused {
    fn from(error: ModelError) -> Self {
        Cause::Model(error).into()
    }
}

impl From<pivot::Error> for Refused {
    fn from(error: pivot::Error) -> Self {
        use pivot::Error as E;
        let at = match error {
            E::Model(error) => return error.into(),
            E::Missing(at)
            | E::Kept { anchor: at, .. }
            | E::MissingSource(at)
            | E::Conflict(at)
            | E::InvalidHeader(at)
            | E::HeaderChanged(at) => Some(at),
            E::Table(_) | E::Grouping(_) | E::Formula(_) | E::CacheUnavailable => None,
        };
        Self {
            site: at.map(Site::Cell),
            ..Cause::Pivot(error).into()
        }
    }
}

impl From<RenderError> for Refused {
    fn from(error: RenderError) -> Self {
        Cause::Render(error).into()
    }
}

impl From<SearchError> for Refused {
    fn from(error: SearchError) -> Self {
        match error {
            SearchError::InvalidPattern => Cause::InvalidPattern.into(),
            SearchError::InvalidRange => ModelError::InvalidLocation.into(),
            SearchError::Cancelled => ModelError::Cancelled.into(),
        }
    }
}

impl From<FindError> for Refused {
    fn from(error: FindError) -> Self {
        match error {
            FindError::Model(error) => error.into(),
            FindError::Search(error) => error.into(),
        }
    }
}

type Result<T> = std::result::Result<T, Refused>;

/// A committed version, or `None` when the command changed a view only.
type Done = (Option<Snapshot>, u64);

fn listed(changes: &ChangeSet) -> usize {
    let ChangeSet {
        inserted,
        updated,
        removed,
        reordered,
        invalidated,
        styles,
        theme: _,
        workbook: _,
        protection: _,
        slides,
        comments,
        external,
        cells,
    } = changes;
    [inserted, updated, removed, reordered, invalidated]
        .map(|ids| ids.len())
        .iter()
        .sum::<usize>()
        + styles.len()
        + slides.len()
        + comments.len()
        + external.len()
        + cells.len()
}

/// Runs operations as one edit of a document that no desk shows.
pub fn apply(
    (session, fonts): (&Session<'_>, &Fonts),
    expected: Version,
    operations: &[Operation],
    cancelled: &dyn Fn() -> bool,
) -> Result<Snapshot> {
    transact(
        (session, fonts),
        expected,
        operations,
        &Cell::new(0),
        cancelled,
    )
}

/// Runs operations as one edit and names the one that stopped it.
fn transact(
    (session, fonts): (&Session<'_>, &Fonts),
    expected: Version,
    operations: &[Operation],
    changed_rules: &Cell<usize>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Snapshot> {
    if operations.is_empty() {
        return Err(ModelError::InvalidLocation.into());
    }
    let input = session.input(expected.document).ok();
    let failed = Cell::new(None);
    let result = session.document(expected.document)?.edit(expected, |tx| {
        for (step, operation) in operations.iter().enumerate() {
            let applied = if cancelled() {
                Err(ModelError::Cancelled.into())
            } else {
                let count = operation.changed_rules(tx.model());
                operation
                    .apply(tx, (input, fonts), cancelled)
                    .and_then(|()| {
                        changed_rules.set(changed_rules.get() + count?);
                        Ok(())
                    })
            };
            if let Err(cause) = applied {
                failed.set(Some(Refused {
                    cause,
                    step: Some(step),
                    site: operation.site(tx.model()),
                }));
                return Err(ModelError::Cancelled);
            }
        }
        // The last chance to stop. A refusal noted by an operation must not be published.
        if cancelled() {
            return Err(ModelError::Cancelled);
        }
        Ok(())
    });
    result.map_err(|error| failed.get().unwrap_or_else(|| error.into()))
}

/// A cut that names another version or another document.
fn stale(cut: Version, current: Version) -> Refused {
    if cut.document != current.document {
        return ModelError::WrongDocument.into();
    }
    let error = ModelError::StaleRevision {
        expected: cut.revision,
        actual: current.revision,
    };
    error.into()
}

/// The views of one open document with the layout and the fonts they share.
#[derive(Default)]
pub struct Desk {
    views: BTreeMap<u64, Seat>,
    pages: Pagination,
    /// The pages of the review views that are not in use, by view.
    others: [Pagination; 3],
    options: PrintOptions,
    fonts_loaded: bool,
    /// A font of the document could not be used, so its text shows another one.
    fonts_failed: bool,
    pub fonts: Fonts,
    calculator: Calculator,
    address: Option<String>,
    words: Words,
    /// Shows how far the running call is and can stop it. Replace it before each call.
    pub watch: Arc<Watch>,
    /// The view a request named last.
    recent: Option<u64>,
    /// The selection of a recovered document, for the first view that shows it.
    recovered: Option<(Version, RecordedSelection)>,
}

impl Desk {
    /// Give the first view of a rebuilt document the selection that was recorded with it.
    pub fn resume(&mut self, version: Version, rebuilt: &Rebuilt) {
        let selected = rebuilt.selection();
        self.recovered = (!selected.is_empty()).then(|| (version, selected.clone()));
    }

    /// The view the user works in: the focused one, or else the one used last.
    pub fn active_view(&self) -> Option<&View> {
        let focused = self.views.values().find(|seat| seat.view.focused());
        focused
            .or_else(|| self.views.get(&self.recent?))
            .or_else(|| self.views.values().next_back())
            .map(|seat| &seat.view)
    }

    fn view(&self, number: u64) -> Result<&View> {
        Ok(&self.views.get(&number).ok_or(Cause::MissingView)?.view)
    }

    pub fn add_font(&mut self, data: std::sync::Arc<[u8]>) -> std::result::Result<(), LayoutError> {
        self.fonts.add_embedded(data)?;
        self.forget();
        Ok(())
    }

    /// See `Fonts::set_chart_word`.
    pub fn set_chart_word(&mut self, word: ChartWord, text: &str) {
        self.fonts.set_chart_word(word, text);
        self.forget();
    }

    /// Reads the fonts embedded in the file when its first view needs them.
    fn load_fonts(&mut self, session: &Session<'_>, id: DocumentId) {
        if std::mem::replace(&mut self.fonts_loaded, true) {
            return;
        }
        if let Err(error) = session.add_embedded_fonts(id, &mut self.fonts) {
            // The text stays readable in another font, which every picture then reports.
            eprintln!("stage=embedded_fonts error={error:?}");
            self.fonts_failed = true;
        }
    }

    /// No picture of any view can be updated in part any more.
    fn forget(&mut self) {
        for seat in self.views.values_mut() {
            seat.drawn = None;
        }
    }

    /// Runs one command. After an error the document and its views are as before.
    pub fn apply(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        clipboard: &mut Clipboard,
        request: &Request,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Update> {
        let document = session.document(id)?;
        let current = document.snapshot()?.version();
        let expected = request.basis.version(current);
        if !request.command.ignores_basis() {
            document.checked_snapshot(expected)?;
        }
        if let Some(number) = request.view
            && !matches!(request.command, Command::AttachView(_))
        {
            self.view(number)?;
        }
        let (mut copied, mut calculated, mut left_out) = (None, None, 0);
        let (mut lost_changes, changed_rules) = (0, Cell::new(0));
        let mut lost_fields = LostFields::default();
        let (snapshot, replaced) = match request.command {
            Command::Copy | Command::Cut => {
                let number = request.view.ok_or(Cause::MissingView)?;
                let cut = request.command == Command::Cut;
                if cut && document.is_read_only() {
                    return Err(ModelError::ReadOnly.into());
                }
                let content = session.copy_selection(self.view(number)?, expected)?;
                let content = content.with_address(self.address.clone());
                copied = Some(clipboard.hold(session, content, cut)?);
                (None, 0)
            }
            Command::FinishCut(number) => {
                let content = clipboard.cut(number)?;
                if content.version() != expected {
                    return Err(stale(content.version(), expected));
                }
                let snapshot = session.finish_cut(content)?;
                clipboard.settle(number)?;
                (Some(snapshot), 0)
            }
            Command::AbandonCut(number) => {
                clipboard.settle(number)?;
                (None, 0)
            }
            Command::HoldClip(ref data) => {
                copied = Some(clipboard.receive(session, data)?);
                (None, 0)
            }
            Command::HoldHtml {
                ref text,
                ref fragment,
                locale,
                year,
            } => {
                let culture = Culture {
                    locale,
                    year,
                    ..Culture::default()
                };
                copied = clipboard.import(session, read_html(text, fragment.clone(), culture)?)?;
                (None, 0)
            }
            Command::HoldRtf(ref data) => {
                copied = clipboard.import(session, read_rtf(data)?)?;
                (None, 0)
            }
            Command::SetWords(ref words) => {
                for (word, text) in [
                    (ChartWord::Title, &words.chart_title),
                    (ChartWord::AxisTitle, &words.axis_title),
                    (ChartWord::Increase, &words.increase),
                    (ChartWord::Decrease, &words.decrease),
                    (ChartWord::Total, &words.total),
                ] {
                    self.fonts.set_chart_word(word, text);
                }
                self.words.clone_from(words);
                self.forget();
                (None, 0)
            }
            Command::SetAddress(ref address) => {
                if let Some(address) = address {
                    eoc_io::check_workbook_address(address)?;
                }
                self.address.clone_from(address);
                (None, 0)
            }
            Command::PasteClip(number) => {
                let clip = clipboard.clip(number)?;
                self.load_fonts(session, id);
                let seat = request.view.and_then(|view| self.views.get_mut(&view));
                let seat = seat.ok_or(Cause::MissingView)?;
                let current = document.snapshot()?;
                let slide = match screen::shown(current.model(), seat) {
                    Some(Shown::Slide(slide)) => Some(slide),
                    _ => None,
                };
                let pasted = session.paste_clip(
                    &mut seat.view,
                    expected,
                    clip,
                    slide,
                    (&mut self.fonts, &self.words.picture, cancelled),
                )?;
                let notes = clipboard.notes(number)?;
                left_out = pasted.left_out + notes.lost_rules as usize;
                lost_changes = notes.lost_changes;
                (Some(pasted.snapshot), 0)
            }
            Command::Calculate { scope, now, seed } => {
                let context = Context {
                    now,
                    seed,
                    cell_limit: CALCULATION_CELLS,
                };
                let report = self.calculate(document, expected, scope, context)?;
                calculated = Some(CalculationReport {
                    evaluated: report.evaluated.len(),
                    failed: report.failures.len(),
                    cycles: report.cycles.len(),
                    pending: self.calculator.pending().len(),
                });
                let next = report.snapshot;
                ((next.version() != current).then_some(next), 0)
            }
            Command::RefreshPivot(cell) => {
                let base = document.checked_snapshot(expected)?;
                let anchor = pivot::at(base.model(), cell)?.layout.anchor;
                let flag = self.watch.cancel_flag();
                let next = pivot::refresh_until(document, &base, anchor, flag)?;
                lost_fields = LostFields::of(&pivot::lost_fields(base.model(), next.model())?);
                ((next.version() != current).then_some(next), 0)
            }
            _ => self.run(session, id, expected, request, (&changed_rules, cancelled))?,
        };
        self.recent = request.view.or(self.recent);
        let version = snapshot.as_ref().map_or(current, Snapshot::version);
        Ok(Update {
            copied,
            calculated,
            left_out,
            lost_changes,
            changed_rules: changed_rules.get(),
            lost_fields,
            ..self.update(session, request.view, version, snapshot.as_ref(), replaced)
        })
    }

    fn calculate(
        &mut self,
        document: &Document,
        expected: Version,
        scope: Scope,
        context: Context,
    ) -> Result<calculation::Report> {
        let watch = Arc::clone(&self.watch);
        self.calculator.watch = Some(Arc::clone(&watch));
        let flag = watch.cancel_flag();
        let report = (self.calculator).calculate_until(document, expected, scope, context, flag);
        report.map_err(|error| match error {
            calculation::Error::Model(error) => error.into(),
            calculation::Error::Cancelled => ModelError::Cancelled.into(),
            error => {
                eprintln!("stage=calculate error={error:?}");
                Cause::Calculation.into()
            }
        })
    }

    fn run(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        expected: Version,
        request: &Request,
        (changed_rules, cancelled): (&Cell<usize>, &dyn Fn() -> bool),
    ) -> Result<Done> {
        let document = session.document(id)?;
        let committed = match &request.command {
            Command::Batch(edits) => {
                let mut batch = Vec::new();
                batch
                    .try_reserve_exact(edits.len())
                    .map_err(|_| ModelError::ResourceLimit)?;
                let snapshot = document.checked_snapshot(expected)?;
                for edit in edits {
                    let Edit::Style { target, style } = edit else {
                        batch.push(edit.borrow());
                        continue;
                    };
                    let targets = crate::format::styled(snapshot.model(), &[*target])?;
                    let style = *style;
                    batch.extend(
                        targets
                            .into_iter()
                            .map(|target| BatchEdit::Style { target, style }),
                    );
                }
                document.edit_batch_until(expected, &batch, cancelled)?
            }
            Command::Transaction(operations) => transact(
                (session, &self.fonts),
                expected,
                operations,
                changed_rules,
                cancelled,
            )?,
            Command::Review {
                revisions,
                decision,
            } => match revisions {
                Some(ids) => document.review_selected(expected, ids, *decision)?,
                None => document.review(expected, None, *decision)?,
            },
            Command::Track {
                edit,
                author,
                created_unix_ms: time,
            } => match edit.clone() {
                TrackedEdit::Text {
                    object,
                    bytes,
                    text,
                } => document.track_text(expected, object, bytes, &text, author, *time)?,
                TrackedEdit::Format {
                    object,
                    bytes,
                    format,
                } => document.track_format(expected, object, bytes, format, author, *time)?,
                TrackedEdit::Move {
                    object,
                    bytes,
                    to,
                    at,
                } => document.track_move(expected, object, bytes, (to, at), author, *time)?,
            },
            Command::Undo => document.undo(expected)?,
            Command::Redo => document.redo(expected)?,
            Command::ReplaceAll {
                search,
                replacement,
            } => {
                let compiled = Search::new(&search.pattern, search.options)?;
                let scope = search.scope.clone();
                let (snapshot, count) =
                    session.replace_all(expected, &compiled, scope, replacement, cancelled)?;
                return Ok(((count != 0).then_some(snapshot), count as u64));
            }
            Command::PaintFormat { source, targets } => {
                session.paint_format(expected, *source, targets)?
            }
            Command::ApplyStyle { style, targets } => {
                session.apply_style(expected, *style, targets)?
            }
            Command::AttachView(layout) => {
                let number = request.view.ok_or(Cause::MissingView)?;
                if self.views.contains_key(&number) {
                    return Err(Cause::ViewInUse.into());
                }
                if self.views.len() >= MAX_VIEWS {
                    return Err(ModelError::ResourceLimit.into());
                }
                let mut view = session.attach_view(id, *layout)?;
                if let Some((version, selected)) = self.recovered.take()
                    && version == document.snapshot()?.version()
                {
                    session.select_recorded(&mut view, &selected)?;
                }
                self.load_fonts(session, id);
                self.views.insert(
                    number,
                    Seat {
                        view,
                        shown: None,
                        caret: 0,
                        drawn: None,
                        review: ReviewView::Final,
                        stage: None,
                    },
                );
                return Ok((None, 0));
            }
            Command::DetachView => {
                let number = request.view.ok_or(Cause::MissingView)?;
                self.views.remove(&number).ok_or(Cause::MissingView)?;
                return Ok((None, 0));
            }
            Command::SetDate(date) => {
                self.options.date.clone_from(date);
                self.forget();
                return Ok((None, 0));
            }
            Command::SelectPoint { point, mode } => {
                let number = request.view.ok_or(Cause::MissingView)?;
                self.select_point(session, expected, number, (*point, *mode), cancelled)?;
                return Ok((None, 0));
            }
            command => {
                let seat = request
                    .view
                    .and_then(|number| self.views.get_mut(&number))
                    .ok_or(Cause::MissingView)?;
                let model = document.snapshot()?;
                let model = model.model();
                match *command {
                    Command::ShowSheet(id) => {
                        model.sheet(id).ok_or(ModelError::MissingObject(id))?;
                        seat.shown = Some(Shown::Sheet(id));
                        return Ok((None, 0));
                    }
                    Command::ShowSlide(id) => {
                        model.slide_settings(id)?;
                        seat.shown = Some(Shown::Slide(id));
                        return Ok((None, 0));
                    }
                    Command::SetReview(review) => {
                        if seat.review != review {
                            seat.review = review;
                            seat.drawn = None;
                        }
                        return Ok((None, 0));
                    }
                    _ => {}
                }
                if let Command::UpdateComposition { preedit, caret, .. } = command {
                    compose::check_caret(preedit, *caret)?;
                }
                let done = through_view(session, &mut seat.view, expected, command)?;
                match command {
                    Command::BeginComposition => seat.caret = 0,
                    Command::UpdateComposition { caret, .. } => seat.caret = *caret,
                    _ => {}
                }
                return Ok((done, 0));
            }
        };
        Ok((Some(committed), 0))
    }

    /// Describes a finished command. The commit stands, so nothing here may turn into an error.
    fn update(
        &mut self,
        session: &Session<'_>,
        number: Option<u64>,
        version: Version,
        committed: Option<&Snapshot>,
        replaced: u64,
    ) -> Update {
        let changes = committed.map_or_else(
            || Some(ChangeSet::default()),
            |snapshot| {
                let changes = snapshot.changes();
                (listed(changes) <= UPDATE_ITEMS).then(|| changes.clone())
            },
        );
        let mut update = Update {
            version: version.into(),
            changes,
            actions: Vec::new(),
            view: None,
            areas: None,
            replaced,
            copied: None,
            left_out: 0,
            lost_changes: 0,
            changed_rules: 0,
            calculated: None,
            lost_fields: LostFields::default(),
        };
        let Some((number, view)) =
            number.and_then(|number| Some((number, &mut self.views.get_mut(&number)?.view)))
        else {
            return update;
        };
        let mut report = describe(session, number, view);
        if report.is_err() {
            // An undo or a removal can take away the text that was selected.
            report = session
                .select_targets(view, version, &[])
                .and_then(|()| describe(session, number, view));
        }
        match report {
            Ok(report) => {
                let small = report.targets.len() + report.ranges.len() <= UPDATE_ITEMS
                    && report
                        .composition
                        .as_ref()
                        .is_none_or(|composing| composing.preedit.len() <= UPDATE_TEXT);
                update.view = small.then_some(report);
            }
            Err(error) => eprintln!("stage=view_report error={error:?}"),
        }
        update.actions = actions(session, view, version);
        let current = session
            .document(version.document)
            .and_then(|document| document.snapshot());
        let areas = current
            .map_err(Refused::from)
            .and_then(|snapshot| self.areas(session, snapshot, number));
        match areas {
            Ok(areas) => update.areas = areas,
            // The next picture refuses with the same cause.
            Err(refused) => eprintln!("stage=view_areas error={:?}", refused.cause),
        }
        update
    }
}

fn actions(session: &Session<'_>, view: &View, version: Version) -> Vec<(Action, Availability)> {
    session
        .action_states(view, version)
        .into_iter()
        .map(|(action, state)| (action, state.into()))
        .collect()
}

fn describe(
    session: &Session<'_>,
    number: u64,
    view: &View,
) -> std::result::Result<ViewReport, ModelError> {
    let state = session.view_state(view)?;
    Ok(ViewReport {
        view: number,
        version: state.version.into(),
        layout: state.layout,
        viewport: state.viewport,
        focused: state.focused,
        targets: state.targets,
        ranges: state.ranges,
        composition: state.composition.map(|composition| Composing {
            id: composition.id,
            preedit: composition.preedit,
        }),
        can_go_back: state.can_go_back,
    })
}

fn through_view(
    session: &Session<'_>,
    view: &mut View,
    expected: Version,
    command: &Command,
) -> Result<Option<Snapshot>> {
    let committed = match command {
        Command::Type(text) => session.type_text(view, expected, text)?,
        Command::Paste(values) => {
            let values: Vec<_> = values.iter().map(String::as_str).collect();
            session.paste_text(view, expected, &values)?
        }
        Command::Delete(direction) => session.delete_text(view, expected, *direction)?,
        Command::DropText { to, at, action } => {
            session.drop_text(view, expected, *to, *at, *action)?
        }
        Command::CommitComposition { id, text } => session.commit_composition(view, *id, text)?,
        other => {
            change_view(session, view, expected, other)?;
            return Ok(None);
        }
    };
    Ok(Some(committed))
}

fn change_view(
    session: &Session<'_>,
    view: &mut View,
    expected: Version,
    command: &Command,
) -> Result<()> {
    match command {
        Command::SetLayout(layout) => view.set_layout(*layout),
        Command::SetViewport(viewport) => {
            view.set_viewport(*viewport);
        }
        Command::ZoomAt { zoom, anchor } => {
            view.zoom_at(*zoom, *anchor)?;
        }
        Command::Reveal(rect) => {
            view.reveal(*rect)?;
        }
        Command::SetFocused(focused) => view.set_focused(*focused),
        Command::SelectTargets(targets) => session.select_targets(view, expected, targets)?,
        Command::SelectTarget { target, mode } => {
            session.select_target(view, expected, *target, *mode)?;
        }
        Command::SelectText { target, at, mode } => {
            session.select_text(view, expected, *target, *at, *mode)?;
        }
        Command::MoveCaret { movement, extend } => {
            session.move_caret(view, expected, *movement, *extend)?;
        }
        Command::GoBack => {
            session.go_back(view, expected)?;
        }
        Command::BeginComposition => {
            session.begin_composition(view, expected)?;
        }
        Command::UpdateComposition { id, preedit, .. } => {
            session.update_composition(view, *id, preedit)?;
        }
        Command::CancelComposition(id) => session.cancel_composition(view, *id)?,
        Command::AttachView(_)
        | Command::DetachView
        | Command::ShowSheet(_)
        | Command::ShowSlide(_)
        | Command::SetReview(_)
        | Command::SetDate(_)
        | Command::SelectPoint { .. }
        | Command::CommitComposition { .. }
        | Command::Type(_)
        | Command::Paste(_)
        | Command::Delete(_)
        | Command::DropText { .. }
        | Command::Copy
        | Command::Cut
        | Command::FinishCut(_)
        | Command::AbandonCut(_)
        | Command::HoldClip(_)
        | Command::HoldHtml { .. }
        | Command::HoldRtf(_)
        | Command::SetAddress(_)
        | Command::SetWords(_)
        | Command::PasteClip(_)
        | Command::Calculate { .. }
        | Command::RefreshPivot(_)
        | Command::Batch(_)
        | Command::Transaction(_)
        | Command::Review { .. }
        | Command::Track { .. }
        | Command::Undo
        | Command::Redo
        | Command::ReplaceAll { .. }
        | Command::PaintFormat { .. }
        | Command::ApplyStyle { .. } => return Err(ModelError::InternalError.into()),
    }
    Ok(())
}
