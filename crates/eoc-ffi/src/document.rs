use std::cell::Cell;
use std::fs::File;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, RwLockReadGuard, Weak};

use eoc::model::{
    CellAddress, CellValue, DocumentId, EditTarget, Model, ModelError, ObjectId, ParagraphPlace,
    Snapshot, Transaction, Version, tasks,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit;
use eoc::table::eval::Context;
use eoc::table::pivot;
use eoc::text::{ChartWord, Fonts};
use eoc::{
    Conformance, DocumentApp, FileError, FileFormat, ImportFormat, Input, OdfVersion, SavePlan,
    SaveTarget, Session,
};
use zeroize::Zeroizing;

use crate::abi::*;
use crate::buffer::Buffer;
use crate::engine::{Engine, event};
use crate::failure::{Failure, contain, guard};
use crate::raw::{Output, Place, bytes, check_array, fill, input, inputs, text, value};
use crate::registry;
use crate::snapshot::SnapshotCell;
use crate::task::{Outcome, Task};

struct Source {
    file: File,
    credential: Option<Zeroizing<Vec<u8>>>,
}

/// The session borrows from `source`, so it is declared first and dropped first.
struct Opened {
    session: Session<'static>,
    id: DocumentId,
    source: Option<Arc<Source>>,
}

/// Publishes the end of a document after the fields declared before it are gone.
struct Farewell {
    engine: Arc<Engine>,
    handle: OnceLock<u64>,
}

impl Drop for Farewell {
    fn drop(&mut self) {
        if let Some(&handle) = self.handle.get() {
            self.engine.publish(eoc_event {
                document: handle,
                ..event(EOC_EVENT_DOCUMENT_CLOSED, handle)
            });
        }
    }
}

pub(crate) struct DocumentCell {
    pub(crate) id: DocumentId,
    closed: AtomicBool,
    isolated: AtomicBool,
    calculator: Mutex<Calculator>,
    fonts: Mutex<Option<Fonts>>,
    tasks: Mutex<Vec<Weak<Task>>>,
    session: RwLock<Session<'static>>,
    _source: Option<Arc<Source>>,
    farewell: Farewell,
}

pub(crate) fn revision(version: Version) -> eoc_revision {
    eoc_revision {
        revision: version.revision,
        calculation: version.calculation,
        external: version.external,
    }
}

impl DocumentCell {
    fn new(engine: &Arc<Engine>, opened: Opened) -> Arc<Self> {
        Arc::new(Self {
            id: opened.id,
            closed: AtomicBool::new(false),
            isolated: AtomicBool::new(false),
            calculator: Mutex::default(),
            fonts: Mutex::default(),
            tasks: Mutex::default(),
            session: RwLock::new(opened.session),
            _source: opened.source,
            farewell: Farewell {
                engine: Arc::clone(engine),
                handle: OnceLock::new(),
            },
        })
    }

    pub(crate) fn register(self: Arc<Self>) -> Result<u64, Failure> {
        let handle = registry::insert(self.engine().handle(), 0, Arc::clone(&self))?;
        self.farewell.handle.get_or_init(|| handle);
        Ok(handle)
    }

    pub(crate) fn engine(&self) -> &Arc<Engine> {
        &self.farewell.engine
    }

    pub(crate) fn handle(&self) -> u64 {
        self.farewell.handle.get().copied().unwrap_or_default()
    }

    pub(crate) fn version(&self, revision: eoc_revision) -> Version {
        Version {
            document: self.id,
            revision: revision.revision,
            calculation: revision.calculation,
            external: revision.external,
        }
    }

    fn enter(&self) -> Result<(), Failure> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Failure::handle());
        }
        if self.isolated.load(Ordering::Acquire) {
            return Err(Failure::internal("document.isolated"));
        }
        Ok(())
    }

    /// Waiting for a writer gives up the slot, which the readers before it may need to finish.
    fn session(&self) -> Result<RwLockReadGuard<'_, Session<'static>>, Failure> {
        tasks::read(&self.session)
            .map_err(ModelError::from)?
            .map_err(Failure::poisoned)
    }

    /// Run a query. A panic isolates the document.
    pub(crate) fn read<R>(
        &self,
        work: impl FnOnce(&Session<'static>) -> Result<R, Failure>,
    ) -> Result<R, Failure> {
        self.enter()?;
        let session = self.session()?;
        contain(|| work(&session)).unwrap_or_else(|| {
            self.isolated.store(true, Ordering::Release);
            Err(Failure::internal("document.panic"))
        })
    }

    /// Run an edit that publishes at most one revision after `expected`, and announce it.
    pub(crate) fn write<R>(
        &self,
        expected: Version,
        work: impl FnOnce(&Session<'static>) -> Result<(Version, R), Failure>,
    ) -> Result<(Version, R), Failure> {
        self.enter()?;
        let session = self.session()?;
        let result = contain(|| work(&session)).unwrap_or_else(|| {
            self.isolated.store(true, Ordering::Release);
            let unchanged = contain(|| {
                session
                    .document(self.id)
                    .and_then(|document| document.snapshot())
                    .is_ok_and(|snapshot| snapshot.version() == expected)
            });
            Err(if unchanged == Some(true) {
                Failure::internal("document.panic")
            } else {
                Failure::unknown("document.panic")
            })
        });
        drop(session);
        if let Ok((version, _)) = &result
            && *version != expected
        {
            let handle = self.handle();
            self.engine().publish(eoc_event {
                document: handle,
                previous: revision(expected),
                current: revision(*version),
                ..event(EOC_EVENT_DOCUMENT_CHANGED, handle)
            });
        }
        result
    }

    pub(crate) fn with_fonts<R>(
        &self,
        session: &Session<'static>,
        work: impl FnOnce(&mut Fonts) -> Result<R, Failure>,
    ) -> Result<R, Failure> {
        let mut fonts = self.fonts.lock().map_err(Failure::poisoned)?;
        if fonts.is_none() {
            *fonts = Some(session.document_fonts(self.id)?);
        }
        work(fonts.get_or_insert_default())
    }

    /// The fonts a program added or a frame loaded. An edit does not wait for those of the file.
    pub(crate) fn with_loaded_fonts<R>(
        &self,
        work: impl FnOnce(&Fonts) -> Result<R, Failure>,
    ) -> Result<R, Failure> {
        match &*self.fonts.lock().map_err(Failure::poisoned)? {
            Some(fonts) => work(fonts),
            None => work(&Fonts::default()),
        }
    }

    pub(crate) fn track(&self, task: &Arc<Task>) -> Result<(), Failure> {
        let mut tasks = self.tasks.lock().map_err(Failure::poisoned)?;
        tasks.retain(|task| task.strong_count() > 0);
        tasks.push(Arc::downgrade(task));
        drop(tasks);
        if self.closed.load(Ordering::Acquire) {
            task.cancel();
        }
        Ok(())
    }

    fn close(&self) -> Result<(), Failure> {
        self.closed.store(true, Ordering::Release);
        let tasks = mem::take(&mut *self.tasks.lock().map_err(Failure::poisoned)?);
        for task in tasks.iter().filter_map(Weak::upgrade) {
            task.cancel();
        }
        Ok(())
    }

    fn save(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        task: Option<&Arc<Task>>,
    ) -> Result<Option<Vec<u8>>, Failure> {
        self.read(|session| {
            if let Some(task) = task
                && session.input(self.id)?.app() == DocumentApp::Table
                && (target == SaveTarget::NewFile
                    || session.document(self.id)?.needs_write(snapshot)?)
            {
                let observer = Arc::clone(task);
                let bytes =
                    session.encode_workbook(snapshot, target, move |p| observer.observe(p))?;
                return Ok(Some(bytes));
            }
            Ok(match session.prepare_save(snapshot, target)? {
                SavePlan::Unchanged => None,
                SavePlan::Write(bytes) => Some(bytes),
            })
        })
    }
}

fn session_only(
    engine: &Engine,
    open: impl FnOnce(&mut Session<'static>) -> Result<DocumentId, FileError>,
) -> Result<Opened, Failure> {
    let mut session = Session::with_scheduler(engine.scheduler.clone());
    let id = open(&mut session)?;
    Ok(Opened {
        session,
        id,
        source: None,
    })
}

enum Origin {
    Bytes(Vec<u8>, Option<Zeroizing<Vec<u8>>>),
    File(Arc<Source>),
}

#[cfg(windows)]
fn duplicate(native: i64) -> Result<File, Failure> {
    use std::os::windows::io::BorrowedHandle;

    // Zero and the negative pseudo handles do not name a file.
    if native <= 0 {
        return Err(Failure::argument("document.file"));
    }
    // SAFETY: eoc.h requires an open file handle that stays open until this call returns.
    let borrowed = unsafe { BorrowedHandle::borrow_raw(native as isize as *mut c_void) };
    Ok(File::from(borrowed.try_clone_to_owned()?))
}

#[cfg(unix)]
fn duplicate(native: i64) -> Result<File, Failure> {
    use std::os::fd::{BorrowedFd, RawFd};

    let descriptor = RawFd::try_from(native)
        .ok()
        .filter(|&fd| fd >= 0)
        .ok_or_else(|| Failure::argument("document.file"))?;
    // SAFETY: eoc.h requires an open descriptor that stays open until this call returns.
    let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
    Ok(File::from(borrowed.try_clone_to_owned()?))
}

fn copy(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(bytes.len())
        .map_err(Failure::memory)?;
    owned.extend_from_slice(bytes);
    Ok(owned)
}

fn secret(bytes: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, Failure> {
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(Zeroizing::new(copy(bytes)?)))
}

/// The bytes and credential of checked options, borrowed for the exported call.
struct Request<'a> {
    data: &'a [u8],
    credential: &'a [u8],
    file: Option<File>,
}

impl<'a> Request<'a> {
    /// # Safety
    /// The pointers must satisfy the contract of `eoc_open_options` for `'a`.
    unsafe fn new(engine: &Engine, options: &eoc_open_options) -> Result<Self, Failure> {
        // SAFETY: The caller guarantees both ranges.
        let (data, credential) = unsafe {
            (
                bytes(options.data, options.length)?,
                bytes(options.credential, options.credential_length)?,
            )
        };
        let file = match options.source {
            EOC_SOURCE_BYTES if options.file == 0 => None,
            EOC_SOURCE_FILE if data.is_empty() => Some(duplicate(options.file)?),
            _ => return Err(Failure::argument("document.source")),
        };
        if options.reserved != 0 {
            return Err(Failure::argument("abi.reserved"));
        }
        engine.limits.check_input(match &file {
            Some(file) => {
                let found = file.metadata()?;
                // The length of a pipe or device says nothing about how much it holds.
                if !found.is_file() {
                    return Err(Failure::argument("document.file"));
                }
                found.len()
            }
            None => data.len() as u64,
        })?;
        Ok(Self {
            data,
            credential,
            file,
        })
    }

    fn own(self) -> Result<Origin, Failure> {
        let credential = secret(self.credential)?;
        Ok(match self.file {
            Some(file) => Origin::File(Arc::new(Source { file, credential })),
            None => Origin::Bytes(copy(self.data)?, credential),
        })
    }

    fn open(self, engine: &Engine) -> Result<Opened, Failure> {
        match self.file {
            Some(file) => open_file(
                engine,
                Arc::new(Source {
                    file,
                    credential: secret(self.credential)?,
                }),
                None,
            ),
            None => open_bytes(engine, self.data, self.credential, None),
        }
    }
}

/// Only plain workbooks have a cancellable reader.
fn streams(input: Input) -> bool {
    matches!(input, Input::Document(_) | Input::Template(_)) && input.app() == DocumentApp::Table
}

fn open_bytes(
    engine: &Engine,
    data: &[u8],
    credential: &[u8],
    task: Option<&Arc<Task>>,
) -> Result<Opened, Failure> {
    session_only(engine, |session| {
        if !credential.is_empty() {
            return session.open_encrypted_bytes(data, credential);
        }
        match task {
            Some(task) if streams(eoc::probe(data, None)?.input) => {
                let task = Arc::clone(task);
                session.open_workbook_bytes(data, None, move |p| task.observe(p))
            }
            _ => session.open_bytes(data),
        }
    })
}

fn open_file(
    engine: &Engine,
    source: Arc<Source>,
    task: Option<&Arc<Task>>,
) -> Result<Opened, Failure> {
    // SAFETY: The allocation is never moved or changed, and `Opened` and `DocumentCell` drop the session before their share of it.
    let lent: &'static Source = unsafe { &*Arc::as_ptr(&source) };
    let borrowed = || eoc::Source {
        file: &lent.file,
        credential: lent.credential.as_ref().map(|c| c.as_slice()),
    };
    let mut session = Session::with_scheduler(engine.scheduler.clone());
    let id = match task {
        Some(task)
            if lent.credential.is_none() && streams(eoc::probe_file(&lent.file, None)?.input) =>
        {
            let task = Arc::clone(task);
            session.open_workbook(borrowed(), None, move |p| task.observe(p))?
        }
        _ => session.open(borrowed())?,
    };
    Ok(Opened {
        session,
        id,
        source: Some(source),
    })
}

fn conformance(variant: u32) -> Option<Conformance> {
    match variant {
        EOC_VARIANT_DEFAULT => Some(Conformance::Transitional),
        EOC_VARIANT_OOXML_STRICT => Some(Conformance::Strict),
        _ => None,
    }
}

fn odf(variant: u32) -> Option<OdfVersion> {
    match variant {
        EOC_VARIANT_DEFAULT => Some(OdfVersion::V1_4),
        EOC_VARIANT_ODF_1_2 => Some(OdfVersion::V1_2),
        EOC_VARIANT_ODF_1_3 => Some(OdfVersion::V1_3),
        EOC_VARIANT_ODF_1_4_EXTENDED => Some(OdfVersion::V1_4Extended),
        _ => None,
    }
}

pub(crate) fn file_format(format: u32, variant: u32) -> Option<FileFormat> {
    let app = match format {
        EOC_FORMAT_DOCX | EOC_FORMAT_ODT => DocumentApp::Doc,
        EOC_FORMAT_XLSX | EOC_FORMAT_ODS => DocumentApp::Table,
        EOC_FORMAT_PPTX | EOC_FORMAT_ODP => DocumentApp::Show,
        _ => return None,
    };
    match format {
        EOC_FORMAT_DOCX | EOC_FORMAT_XLSX | EOC_FORMAT_PPTX => {
            conformance(variant).map(|class| app.ooxml(class))
        }
        _ => odf(variant).map(|version| app.odf(version)),
    }
}

fn describe_format(format: FileFormat) -> (u32, u32) {
    let class = |class| match class {
        Conformance::Transitional => EOC_VARIANT_DEFAULT,
        Conformance::Strict => EOC_VARIANT_OOXML_STRICT,
    };
    let version = |version| match version {
        OdfVersion::V1_2 => EOC_VARIANT_ODF_1_2,
        OdfVersion::V1_3 => EOC_VARIANT_ODF_1_3,
        OdfVersion::V1_4 => EOC_VARIANT_DEFAULT,
        OdfVersion::V1_4Extended => EOC_VARIANT_ODF_1_4_EXTENDED,
    };
    match format {
        FileFormat::Docx(c) => (EOC_FORMAT_DOCX, class(c)),
        FileFormat::Xlsx(c) => (EOC_FORMAT_XLSX, class(c)),
        FileFormat::Pptx(c) => (EOC_FORMAT_PPTX, class(c)),
        FileFormat::Odt(v) => (EOC_FORMAT_ODT, version(v)),
        FileFormat::Ods(v) => (EOC_FORMAT_ODS, version(v)),
        FileFormat::Odp(v) => (EOC_FORMAT_ODP, version(v)),
    }
}

/// Application, input kind, format and variant.
pub(crate) fn describe_input(input: Input) -> [u32; 4] {
    let app = match input.app() {
        DocumentApp::Doc => EOC_APP_DOC,
        DocumentApp::Table => EOC_APP_TABLE,
        DocumentApp::Show => EOC_APP_SHOW,
    };
    let (kind, (format, variant)) = match input {
        Input::Document(format) => (EOC_INPUT_DOCUMENT, describe_format(format)),
        Input::Template(format) => (EOC_INPUT_TEMPLATE, describe_format(format)),
        Input::Slideshow(class) => (
            EOC_INPUT_SLIDESHOW,
            describe_format(FileFormat::Pptx(class)),
        ),
        Input::MacroEnabled(app) => (
            EOC_INPUT_MACRO_ENABLED,
            describe_format(app.default_format()),
        ),
        Input::Import(format) => {
            let format = match format {
                ImportFormat::Doc => EOC_FORMAT_DOC,
                ImportFormat::Xls => EOC_FORMAT_XLS,
                ImportFormat::Ppt => EOC_FORMAT_PPT,
                ImportFormat::Rtf => EOC_FORMAT_RTF,
                ImportFormat::Txt => EOC_FORMAT_TXT,
                ImportFormat::Csv => EOC_FORMAT_CSV,
                ImportFormat::Tsv => EOC_FORMAT_TSV,
            };
            (EOC_INPUT_IMPORT, (format, EOC_VARIANT_DEFAULT))
        }
    };
    [app, kind, format, variant]
}

pub(crate) fn target(model: &Model, target: eoc_target) -> Result<EditTarget, ModelError> {
    place(model.object_id(target.object)?, target)
}

pub(crate) fn place(object: ObjectId, target: eoc_target) -> Result<EditTarget, ModelError> {
    Ok(match target.kind {
        EOC_TARGET_OBJECT if (target.row, target.column, target.reserved) == (0, 0, 0) => {
            EditTarget::Object(object)
        }
        EOC_TARGET_CELL if target.reserved == 0 => EditTarget::Cell(CellAddress {
            table: object,
            row: target.row,
            column: target.column,
        }),
        _ => return Err(ModelError::InvalidLocation),
    })
}

pub(crate) fn cell_value(edit: &eoc_edit, text: &str) -> Result<CellValue, ModelError> {
    if !text.is_empty() && matches!(edit.value_kind, EOC_VALUE_NUMBER | EOC_VALUE_BOOLEAN) {
        return Err(ModelError::InvalidLocation);
    }
    Ok(match edit.value_kind {
        EOC_VALUE_BLANK if text.is_empty() => CellValue::Blank,
        EOC_VALUE_TEXT => CellValue::Text(text.into()),
        EOC_VALUE_NUMBER => CellValue::Number(edit.number),
        EOC_VALUE_BOOLEAN if edit.number == 0.0 || edit.number == 1.0 => {
            CellValue::Boolean(edit.number == 1.0)
        }
        EOC_VALUE_ERROR => CellValue::Error(text.into()),
        EOC_VALUE_FORMULA => CellValue::Formula(text.into()),
        _ => return Err(ModelError::InvalidLocation),
    })
}

pub(crate) fn position(offset: u64) -> Result<usize, ModelError> {
    usize::try_from(offset).map_err(|_| ModelError::InvalidLocation)
}

pub(crate) fn none(target: &eoc_target) -> bool {
    (
        target.object,
        target.row,
        target.column,
        target.kind,
        target.reserved,
    ) == (0, 0, 0, 0, 0)
}

/// Whether the fields this kind of edit does not use are zero.
pub(crate) fn unused_fields_are_zero(edit: &eoc_edit) -> bool {
    let text = edit.text_length == 0;
    let value = edit.value_kind == 0 && edit.number.to_bits() == 0;
    match edit.kind {
        EOC_EDIT_INSERT_PARAGRAPH => value && (edit.start, edit.end) == (0, 0),
        EOC_EDIT_REPLACE_TEXT => value,
        EOC_EDIT_SET_CELL => (edit.start, edit.end) == (0, 0),
        EOC_EDIT_MOVE_OBJECT => text && value && edit.end == 0,
        EOC_EDIT_REMOVE_OBJECT => text && value && (edit.start, edit.end) == (0, 0),
        _ => true,
    }
}

fn apply(
    transaction: &mut Transaction<'_>,
    edit: &eoc_edit,
    text: &str,
) -> Result<ObjectId, ModelError> {
    if !unused_fields_are_zero(edit) {
        return Err(ModelError::InvalidLocation);
    }
    if edit.kind == EOC_EDIT_INSERT_PARAGRAPH {
        let place = if none(&edit.target) {
            ParagraphPlace::End
        } else {
            match target(transaction.model(), edit.target)? {
                EditTarget::Object(id) => ParagraphPlace::Before(id),
                _ => return Err(ModelError::InvalidLocation),
            }
        };
        return transaction.insert_paragraph(text.into(), place);
    }
    let target = target(transaction.model(), edit.target)?;
    match (edit.kind, target) {
        (EOC_EDIT_REPLACE_TEXT, _) => {
            let range = position(edit.start)?..position(edit.end)?;
            transaction.replace_utf8(target, &[(range, text)])?;
        }
        (EOC_EDIT_SET_CELL, EditTarget::Cell(cell)) => {
            edit::set_value(transaction, cell, cell_value(edit, text)?)?;
        }
        (EOC_EDIT_MOVE_OBJECT, EditTarget::Object(id)) => {
            transaction.move_to(id, position(edit.start)?)?;
        }
        (EOC_EDIT_REMOVE_OBJECT, EditTarget::Object(id)) => {
            transaction.remove(id)?;
        }
        _ => return Err(ModelError::InvalidLocation),
    }
    Ok(target.object())
}

pub(crate) fn chart_word(word: u32) -> Result<ChartWord, Failure> {
    match word {
        EOC_CHART_WORD_TITLE => Ok(ChartWord::Title),
        EOC_CHART_WORD_AXIS_TITLE => Ok(ChartWord::AxisTitle),
        EOC_CHART_WORD_INCREASE => Ok(ChartWord::Increase),
        EOC_CHART_WORD_DECREASE => Ok(ChartWord::Decrease),
        EOC_CHART_WORD_TOTAL => Ok(ChartWord::Total),
        _ => Err(Failure::argument("document.chart_word")),
    }
}

fn save_target(target: u32) -> Result<SaveTarget, Failure> {
    match target {
        EOC_SAVE_ORIGINAL => Ok(SaveTarget::Original),
        EOC_SAVE_NEW_FILE => Ok(SaveTarget::NewFile),
        _ => Err(Failure::argument("document.save_target")),
    }
}

/// # Safety
/// `expected` and `result` must satisfy the contract of the exported undo and redo.
unsafe fn travel(
    document: eoc_document,
    expected: *const eoc_revision,
    result: *mut eoc_revision,
    step: fn(&eoc::model::Document, Version) -> Result<Snapshot, ModelError>,
) -> eoc_status {
    guard(|| {
        // SAFETY: The caller guarantees both values.
        let (expected, output) = unsafe { (value(expected)?, Place::new(result)?) };
        let document = registry::get::<DocumentCell>(document)?;
        let expected = document.version(expected);
        let (version, ()) = document.write(expected, |session| {
            let snapshot = step(session.document(document.id)?, expected)?;
            Ok((snapshot.version(), ()))
        })?;
        output.write(revision(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_probe(
    data: *const u8,
    length: u64,
    extension: *const c_char,
    extension_length: u64,
    info: *mut eoc_probe_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable ranges and a writable sized struct.
        let (data, extension, output) = unsafe {
            (
                bytes(data, length)?,
                text(extension, extension_length)?,
                Output::new(info)?,
            )
        };
        let probe = eoc::probe(data, (!extension.is_empty()).then_some(extension))?;
        let [app, input, format, variant] = describe_input(probe.input);
        output.write(eoc_probe_info {
            size: 0,
            version: 0,
            app,
            input,
            format,
            variant,
            read_only: probe.read_only.into(),
            extension_conflict: probe.extension_conflict.into(),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_create(
    engine: eoc_engine,
    format: u32,
    variant: u32,
    document: *mut eoc_document,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(document)? };
        let engine = registry::get::<Engine>(engine)?;
        let format =
            file_format(format, variant).ok_or_else(|| Failure::argument("document.format"))?;
        let opened = session_only(&engine, |session| session.create(format))?;
        output.write(DocumentCell::new(&engine, opened).register()?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_open(
    engine: eoc_engine,
    options: *const eoc_open_options,
    document: *mut eoc_document,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(document)?) };
        let engine = registry::get::<Engine>(engine)?;
        // SAFETY: eoc.h requires the ranges to stay readable until this call returns.
        let opened = unsafe { Request::new(&engine, &options)? }.open(&engine)?;
        output.write(DocumentCell::new(&engine, opened).register()?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_open_async(
    engine: eoc_engine,
    options: *const eoc_open_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(task)?) };
        let engine = registry::get::<Engine>(engine)?;
        // SAFETY: eoc.h requires the ranges to stay readable until this call returns.
        let origin = unsafe { Request::new(&engine, &options)? }.own()?;
        let owner = Arc::clone(&engine);
        let job = move |task: &Arc<Task>| {
            let opened = match origin {
                Origin::Bytes(data, credential) => {
                    let credential = credential.as_ref().map_or(&[][..], |c| c.as_slice());
                    open_bytes(&owner, &data, credential, Some(task))?
                }
                Origin::File(source) => open_file(&owner, source, Some(task))?,
            };
            task.check()?;
            Ok(Outcome::Document(DocumentCell::new(&owner, opened)))
        };
        let (handle, _) = Task::start(&engine, None, EOC_TASK_OPEN, Box::new(job))?;
        output.write(handle);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_info_get(
    document: eoc_document,
    info: *mut eoc_document_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let cell = registry::get::<DocumentCell>(document)?;
        let info = cell.read(|session| {
            let document = session.document(cell.id)?;
            let [app, input, format, variant] = describe_input(session.input(cell.id)?);
            let version = document.snapshot()?.version();
            Ok(eoc_document_info {
                size: 0,
                version: 0,
                app,
                input,
                format,
                variant,
                read_only: document.is_read_only().into(),
                modified: document.is_modified()?.into(),
                can_undo: document.can_undo(version)?.into(),
                can_redo: document.can_redo(version)?.into(),
                saved_revision: document.saved_revision()?,
                revision: revision(version),
            })
        })?;
        output.write(info);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_edit(
    document: eoc_document,
    expected: *const eoc_revision,
    edits: *const eoc_edit,
    count: u64,
    objects: *mut u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        check_array(objects)?;
        // SAFETY: eoc.h requires readable values, `count` readable edits and a writable revision.
        let (expected, edits, output) =
            unsafe { (value(expected)?, inputs(edits, count)?, Place::new(result)?) };
        if edits.is_empty() {
            return Err(Failure::argument("document.edits"));
        }
        let mut texts = Vec::new();
        texts
            .try_reserve_exact(edits.len())
            .map_err(Failure::memory)?;
        for (index, edit) in edits.iter().enumerate() {
            // SAFETY: eoc.h requires the text of every edit to stay readable until this call returns.
            texts.push(unsafe { text(edit.text, edit.text_length) }.map_err(|e| e.edit(index))?);
        }
        let mut changed = Vec::new();
        changed
            .try_reserve_exact(edits.len())
            .map_err(Failure::memory)?;
        let cell = registry::get::<DocumentCell>(document)?;
        let expected = cell.version(expected);
        let failed = Cell::new(None);
        let (version, ()) = cell.write(expected, |session| {
            let snapshot = session
                .document(cell.id)?
                .edit(expected, |transaction| {
                    for (index, (edit, text)) in edits.iter().zip(&texts).enumerate() {
                        failed.set(Some(index));
                        changed.push(apply(transaction, edit, text)?.value());
                    }
                    failed.set(None);
                    Ok(())
                })
                .map_err(|error| match failed.get() {
                    Some(index) => Failure::from(error).edit(index),
                    None => error.into(),
                })?;
            Ok((snapshot.version(), ()))
        })?;
        // SAFETY: eoc.h requires null or room for one object per edit.
        unsafe { fill(objects, &changed) };
        output.write(revision(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_undo(
    document: eoc_document,
    expected: *const eoc_revision,
    result: *mut eoc_revision,
) -> eoc_status {
    // SAFETY: eoc.h requires both values.
    unsafe { travel(document, expected, result, eoc::model::Document::undo) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_redo(
    document: eoc_document,
    expected: *const eoc_revision,
    result: *mut eoc_revision,
) -> eoc_status {
    // SAFETY: eoc.h requires both values.
    unsafe { travel(document, expected, result, eoc::model::Document::redo) }
}

/// Names of fields, each followed by a zero byte, which no name contains.
pub(crate) fn name_buffer<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<eoc_buffer, Failure> {
    let mut bytes = Vec::new();
    for name in names {
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
    }
    // The refresh is done, and only the names of the lost fields are missing.
    registry::insert_buffer(Buffer::Bytes(bytes)).map_err(|_| Failure::unknown("pivot.names"))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_refresh_pivot(
    document: eoc_document,
    expected: *const eoc_revision,
    report: *const eoc_target,
    result: *mut eoc_revision,
    names: *mut eoc_buffer,
    more: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable values and three writable ones.
        let (expected, report, output, holder, rest) = unsafe {
            (
                value(expected)?,
                value(report)?,
                Place::new(result)?,
                Place::new(names)?,
                Place::new(more)?,
            )
        };
        let cell = registry::get::<DocumentCell>(document)?;
        let expected = cell.version(expected);
        let (version, lost) = cell.write(expected, |session| {
            let document = session.document(cell.id)?;
            let base = document.checked_snapshot(expected)?;
            let EditTarget::Cell(at) = target(base.model(), report)? else {
                return Err(Failure::argument("pivot.report"));
            };
            let anchor = pivot::at(base.model(), at)?.layout.anchor;
            let next = pivot::refresh(document, &base, anchor)?;
            Ok((
                next.version(),
                pivot::lost_fields(base.model(), next.model())?,
            ))
        })?;
        holder.write(name_buffer(pivot::lost_names(&lost))?);
        rest.write(0);
        output.write(revision(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_add_font(
    document: eoc_document,
    data: *const u8,
    length: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable range.
        let data = unsafe { bytes(data, length)? };
        let cell = registry::get::<DocumentCell>(document)?;
        cell.engine().limits.check_input(length)?;
        cell.read(|session| {
            cell.with_fonts(session, |fonts| {
                fonts
                    .add_embedded(data.into())
                    .map(drop)
                    .map_err(Failure::from)
            })
        })?;
        let mut session = cell.session.write().map_err(Failure::poisoned)?;
        session.resources_changed()?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_set_chart_word(
    document: eoc_document,
    word: u32,
    value: *const c_char,
    length: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable range.
        let value = unsafe { text(value, length)? };
        let word = chart_word(word)?;
        let cell = registry::get::<DocumentCell>(document)?;
        cell.engine().limits.check_input(length)?;
        cell.read(|session| {
            cell.with_fonts(session, |fonts| {
                fonts.set_chart_word(word, value);
                Ok(())
            })
        })?;
        let mut session = cell.session.write().map_err(Failure::poisoned)?;
        session.resources_changed()?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_recalculate_async(
    document: eoc_document,
    options: *const eoc_recalculate_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(task)?) };
        let handle = document;
        let cell = registry::get::<DocumentCell>(handle)?;
        let command = match options.command {
            EOC_RECALCULATE_CHANGED => Command::Recalculate,
            EOC_RECALCULATE_FULL => Command::Full,
            EOC_RECALCULATE_REBUILD => Command::Rebuild,
            _ => return Err(Failure::argument("document.recalculate")),
        };
        let context = Context {
            now: options.now,
            seed: options.seed,
            cell_limit: position(options.cell_limit)?,
        };
        cell.read(|session| {
            if session.input(cell.id)?.app() != DocumentApp::Table {
                return Err(Failure::new(EOC_UNSUPPORTED, "document.recalculate"));
            }
            Ok(())
        })?;
        let expected = cell.version(options.expected);
        let parallelism = std::num::NonZeroUsize::new(options.parallelism as usize);
        let owner = Arc::clone(&cell);
        let job = move |task: &Arc<Task>| {
            // Another task keeps this lock across its checkpoints.
            let mut calculator = tasks::lock(&owner.calculator)
                .map_err(ModelError::from)?
                .map_err(Failure::poisoned)?;
            calculator.parallelism = parallelism;
            let (version, failed) = owner.write(expected, |session| {
                let document = session.document(owner.id)?;
                let report = calculator.calculate_until(
                    document,
                    expected,
                    command,
                    context,
                    task.cancelled(),
                )?;
                Ok((report.snapshot.version(), report.failures.len() as u64))
            })?;
            Ok(Outcome::Revision(revision(version), failed))
        };
        let (started, task) = Task::start(
            cell.engine(),
            Some(&cell),
            EOC_TASK_RECALCULATE,
            Box::new(job),
        )?;
        cell.track(&task)?;
        output.write(started);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_save(
    document: eoc_document,
    snapshot: eoc_snapshot,
    target: u32,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(buffer)? };
        let cell = registry::get::<DocumentCell>(document)?;
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        let bytes = cell.save(&snapshot.0, save_target(target)?, None)?;
        output.write(match bytes {
            Some(bytes) => registry::insert_buffer(Buffer::Bytes(bytes))?,
            None => 0,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_save_async(
    document: eoc_document,
    snapshot: eoc_snapshot,
    target: u32,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(task)? };
        let handle = document;
        let cell = registry::get::<DocumentCell>(handle)?;
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        let target = save_target(target)?;
        if snapshot.0.version().document != cell.id {
            return Err(ModelError::WrongDocument.into());
        }
        let owner = Arc::clone(&cell);
        let job = move |task: &Arc<Task>| {
            let bytes = owner.save(&snapshot.0, target, Some(task))?;
            task.check()?;
            Ok(bytes.map_or(Outcome::Unchanged, Outcome::Bytes))
        };
        let (started, task) =
            Task::start(cell.engine(), Some(&cell), EOC_TASK_SAVE, Box::new(job))?;
        cell.track(&task)?;
        output.write(started);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_document_mark_saved(
    document: eoc_document,
    snapshot: eoc_snapshot,
) -> eoc_status {
    guard(|| {
        let cell = registry::get::<DocumentCell>(document)?;
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        cell.read(|session| Ok(session.document(cell.id)?.mark_saved(&snapshot.0)?))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_document_close(document: eoc_document) -> eoc_status {
    guard(|| {
        let (cell, _views) = registry::remove::<DocumentCell>(document)?;
        cell.close()
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_snapshot(
    document: eoc_document,
    snapshot: *mut eoc_snapshot,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(snapshot)? };
        let cell = registry::get::<DocumentCell>(document)?;
        let snapshot = cell.read(|session| Ok(session.document(cell.id)?.snapshot()?))?;
        let shared = Arc::new(SnapshotCell::new(snapshot));
        output.write(registry::insert(cell.engine().handle(), 0, shared)?);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::model::Object;

    #[test]
    fn a_panic_isolates_one_document_and_reports_whether_it_published() {
        let (mut engine, mut documents) = (0, [0; 3]);
        // SAFETY: The outputs are live locals and null selects the default options.
        unsafe {
            assert_eq!(
                crate::engine::eoc_engine_create(EOC_ABI_VERSION, std::ptr::null(), &mut engine),
                EOC_OK
            );
            for document in &mut documents {
                assert_eq!(
                    eoc_document_create(engine, EOC_FORMAT_DOCX, EOC_VARIANT_DEFAULT, document),
                    EOC_OK
                );
            }
        }
        let cells = documents.map(|handle| registry::get::<DocumentCell>(handle).unwrap());
        let version = |cell: &DocumentCell| {
            cell.read(|session| Ok(session.document(cell.id)?.snapshot()?.version()))
        };
        let expected = cells.each_ref().map(|cell| version(cell).unwrap());

        let before = cells[0].write(expected[0], |_| -> Result<(Version, ()), Failure> {
            panic!("before the edit")
        });
        let before = before.unwrap_err();
        assert_eq!(
            (before.status, before.commit),
            (EOC_INTERNAL_ERROR, EOC_COMMIT_NONE)
        );

        let after = cells[1].write(expected[1], |session| -> Result<(Version, ()), Failure> {
            session
                .document(cells[1].id)?
                .edit(expected[1], |transaction| {
                    transaction
                        .insert(Object::Paragraph("kept".into()))
                        .map(drop)
                })?;
            panic!("after the edit")
        });
        let after = after.unwrap_err();
        assert_eq!(
            (after.status, after.commit),
            (EOC_COMMIT_UNKNOWN, EOC_COMMIT_MAYBE)
        );

        for cell in &cells[..2] {
            assert_eq!(version(cell).unwrap_err().status, EOC_INTERNAL_ERROR);
        }
        assert_eq!(version(&cells[2]).unwrap(), expected[2]);
        drop(cells);
        for document in documents {
            assert_eq!(eoc_document_close(document), EOC_OK);
        }
        assert_eq!(crate::engine::eoc_engine_close(engine), EOC_OK);
    }
}
