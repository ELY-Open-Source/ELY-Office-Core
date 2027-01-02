//! The candidate's end of the adapter protocol, driving the public SDK.
mod doc;
mod show;
mod table;

use std::convert::Infallible;
use std::fmt::Debug;
use std::fs::{self, File};
use std::io::{self, BufRead, Write as _};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use eoc::doc::{Pagination, PrintOptions};
use eoc::export::PageSelection;
use eoc::export::batch::{self, Content, Signal, Sink, Target};
use eoc::export::image::{Format, ImageOptions, PageSet};
use eoc::model::{DocumentId, EditTarget, Object, ObjectId, Snapshot};
use eoc::render::simd::{Backend, Kernels, Operator};
use eoc::table::calculation::Calculator;
use eoc::text::search::{Search, SearchOptions};
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Conformance, DocumentApp, FileFormat, FindScope, Layout, OdfVersion, SaveTarget, Session,
    Source, View,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::adapter::{Outcome, Refusal, Reply, write};
use crate::operation::{Artifact, Operation, Pass, State, parse};

type Result<T> = std::result::Result<T, Refusal>;

/// Error text up to the first string, since errors may quote document content.
fn code(error: impl Debug) -> Refusal {
    let text = format!("{error:?}");
    let end = text.find('"').unwrap_or(text.len()).min(160);
    Refusal::Refused(text.chars().take(end).collect())
}

fn refuse<T>(key: &str) -> Result<T> {
    Err(Refusal::Refused(key.into()))
}

fn wrong<T>(key: &str) -> Result<T> {
    Err(Refusal::Wrong(key.into()))
}

struct Job {
    operation: Operation,
    state: State,
    pass: Pass,
    format: FileFormat,
    inputs: Vec<PathBuf>,
    output: PathBuf,
    fonts: Vec<PathBuf>,
    target: Value,
    settings: Map<String, Value>,
}

pub fn format(key: &str) -> Option<FileFormat> {
    let (name, version) = key.split_once('-').unwrap_or((key, ""));
    let office = match version {
        "" | "transitional" => Some(Conformance::Transitional),
        "strict" => Some(Conformance::Strict),
        _ => None,
    };
    let open = match version {
        "1.2" => Some(OdfVersion::V1_2),
        "1.3" => Some(OdfVersion::V1_3),
        "" | "1.4" => Some(OdfVersion::V1_4),
        "1.4-extended" => Some(OdfVersion::V1_4Extended),
        _ => None,
    };
    Some(match name {
        "docx" => FileFormat::Docx(office?),
        "xlsx" => FileFormat::Xlsx(office?),
        "pptx" => FileFormat::Pptx(office?),
        "odt" => FileFormat::Odt(open?),
        "ods" => FileFormat::Ods(open?),
        "odp" => FileFormat::Odp(open?),
        _ => return None,
    })
}

/// None is no known path of this machine. The inner None selects automatically.
fn backend(value: &Value) -> Option<Option<Backend>> {
    if value.is_null() {
        return Some(None);
    }
    let name = value.as_str()?;
    let found = Backend::ALL
        .into_iter()
        .find(|b| format!("{b:?}").to_lowercase() == name)?;
    found.check().ok().map(|()| Some(found))
}

pub fn accepts(app: DocumentApp, key: &str, value: &Value) -> bool {
    match (key, app) {
        ("simd", _) => backend(value).is_some(),
        ("parallelism" | "block_size", DocumentApp::Table) => {
            value.is_null() || value.as_u64().is_some_and(|n| n > 0)
        }
        ("layout_cache", DocumentApp::Doc) => value.is_boolean(),
        _ => false,
    }
}

impl Job {
    fn read(v: &Value) -> Option<Self> {
        let paths = |key: &str| -> Option<Vec<PathBuf>> {
            v[key]
                .as_array()?
                .iter()
                .map(|p| p.as_str().map(PathBuf::from))
                .collect()
        };
        Some(Self {
            operation: parse(v["operation"].as_str()?)?,
            state: parse(v["state"].as_str()?)?,
            pass: parse(v["pass"].as_str()?)?,
            format: format(v["format"].as_str()?)?,
            inputs: paths("inputs")?,
            output: v["output"].as_str()?.into(),
            fonts: paths("fonts")?,
            target: v["target"].clone(),
            settings: v["settings"].as_object()?.clone(),
        })
    }

    /// A setting this build cannot switch is refused, never ignored.
    fn check_settings(&self) -> Result<()> {
        let app = self.format.app();
        match self.settings.iter().find(|(k, v)| !accepts(app, k, v)) {
            Some((key, _)) => refuse(&format!("setting:{key}")),
            None => Ok(()),
        }
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.target[key].as_u64()
    }

    fn index(&self, key: &str) -> usize {
        self.number(key).unwrap_or(0) as usize
    }

    fn text(&self, key: &str) -> Result<&str> {
        match self.target[key].as_str() {
            Some(text) if !text.is_empty() => Ok(text),
            _ => refuse(&format!("target:{key}")),
        }
    }

    fn need(&self, key: &str) -> Result<u64> {
        match self.number(key) {
            Some(n) => Ok(n),
            None => refuse(&format!("target:{key}")),
        }
    }
}

struct Open {
    id: DocumentId,
    fonts: Fonts,
    options: PrintOptions,
    pagination: Pagination,
    view: View,
    caret: Option<(EditTarget, usize)>,
    calculator: Calculator,
    /// The bytes that ScanText searches.
    text: String,
    show: show::Live,
}

impl Open {
    fn snapshot(&self, session: &Session<'_>) -> Result<Snapshot> {
        session
            .document(self.id)
            .and_then(|d| d.snapshot())
            .map_err(code)
    }

    fn style(&self) -> TextStyle {
        self.options.default_style.clone()
    }
}

fn attach(session: &Session<'_>, id: DocumentId, job: &Job) -> Result<Open> {
    let mut fonts = session.document_fonts(id).map_err(code)?;
    for path in &job.fonts {
        fonts.load_file(path).map_err(code)?;
    }
    if job.fonts.is_empty() {
        fonts.discover_system();
    }
    let mut options = PrintOptions::default();
    if let Some(family) = job.target["family"].as_str() {
        options.default_style.families = vec![family.into()];
    }
    let side = NonZeroU64::MIN.saturating_add(20_000_000);
    let layout = Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    Ok(Open {
        id,
        fonts,
        options,
        pagination: Pagination::default(),
        view: session.attach_view(id, layout).map_err(code)?,
        caret: None,
        calculator: table::calculator(&job.settings),
        text: String::new(),
        show: show::Live::default(),
    })
}

/// Workbooks open through the streaming path, which decodes large sheets block by block.
fn read(session: &mut Session<'_>, path: &Path, app: DocumentApp) -> Result<DocumentId> {
    let bytes = fs::read(path).map_err(code)?;
    if app == DocumentApp::Table {
        session.open_workbook_bytes(&bytes, None, |_| false)
    } else {
        session.open_bytes(&bytes)
    }
    .map_err(code)
}

fn load(session: &mut Session<'static>, path: &Path, job: &Job) -> Result<Open> {
    let app = job.format.app();
    let id = if job.operation == Operation::Save {
        // The source must outlive the session, and this process serves a single round.
        let file: &'static File = Box::leak(Box::new(File::open(path).map_err(code)?));
        let source = Source {
            file,
            credential: None,
        };
        if app == DocumentApp::Table {
            session.open_workbook(source, None, |_| false)
        } else {
            session.open(source)
        }
        .map_err(code)?
    } else {
        read(session, path, app)?
    };
    attach(session, id, job)
}

fn target_object(snapshot: &Snapshot, index: usize) -> Result<ObjectId> {
    match snapshot.model().order().get(index) {
        Some(&id) => Ok(id),
        None => refuse("target:object"),
    }
}

fn search(job: &Job) -> Result<Search> {
    let options = SearchOptions {
        regex: false,
        case_sensitive: true,
        whole_word: false,
        direction: eoc::Direction::Forward,
    };
    Search::new(job.text("search")?, options).map_err(code)
}

fn matches(session: &Session<'_>, open: &Open, job: &Job) -> Result<usize> {
    let search = search(job)?;
    let version = open.snapshot(session)?.version();
    session
        .find_text(version, &search, FindScope::Document, || false)
        .map(|hits| hits.len())
        .map_err(code)
}

/// Writes and syncs a neighbouring file first, so the reader never sees a partial one.
fn commit(bytes: &[u8], path: &Path) -> Result<()> {
    let partial = path.with_extension("partial");
    let mut file = File::create(&partial).map_err(code)?;
    file.write_all(bytes).map_err(code)?;
    file.sync_all().map_err(code)?;
    drop(file);
    fs::rename(&partial, path).map_err(code)
}

/// The single file of one export.
#[derive(Default)]
struct Shelf(Vec<u8>);

impl Sink for Shelf {
    type Stream = Vec<u8>;
    type Error = Infallible;

    fn open(&mut self, _: batch::File) -> std::result::Result<Vec<u8>, Infallible> {
        Ok(Vec::new())
    }

    fn close(&mut self, stream: Vec<u8>) -> std::result::Result<(), Infallible> {
        self.0 = stream;
        Ok(())
    }

    fn commit(&mut self, _: usize) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn discard(&mut self, _: usize) -> std::result::Result<(), Infallible> {
        self.0.clear();
        Ok(())
    }
}

/// Writes every page as one PDF on the way of the command line, which replaces fonts that forbid
/// embedding.
fn portable(snapshot: &Snapshot, fonts: &Fonts, content: Content, job: &Job) -> Outcome {
    let mut item = Some(batch::Item {
        snapshot: snapshot.clone(),
        fonts: fonts.fork(),
        content,
        selection: PageSelection::default(),
        target: Target::Pdf(Default::default()),
    });
    let mut shelf = Shelf::default();
    let load = |_| item.take().ok_or("loaded twice");
    let mut outcomes = batch::run(1, load, &mut shelf, &mut |_| Signal::Continue);
    let receipt = match outcomes.pop() {
        Some(batch::Outcome::Written(receipt)) => receipt,
        Some(batch::Outcome::Failed { cause, .. }) => return Err(code(cause)),
        Some(batch::Outcome::Cancelled { .. }) | None => return wrong("no_file"),
    };
    for font in &receipt.embedding.replaced {
        eprintln!(
            "stage=export replaced={:?} by={:?} pages={:?}",
            font.names, font.replacements, font.pages
        );
    }
    commit(&shelf.0, &job.output)?;
    Ok(Reply {
        artifact: Some(Artifact::File),
        facts: facts([("pages", json!(receipt.pages.len()))]),
        ..Reply::default()
    })
}

/// Writes the only selected page as a PNG.
fn picture(mut pages: PageSet<'_>, job: &Job) -> Outcome {
    let options = ImageOptions {
        dpi: 144,
        ..ImageOptions::default()
    };
    let image = pages.image(0, &options, &mut || false).map_err(code)?;
    let mut bytes = Vec::new();
    image
        .encode(Format::Png, &mut bytes, &mut || false)
        .map_err(code)?;
    commit(&bytes, &job.output)?;
    Ok(Reply {
        artifact: Some(Artifact::File),
        facts: facts([("pages", json!(pages.pages().len()))]),
        ..Reply::default()
    })
}

/// The page of an image. Manifest pages count from zero.
fn exported(job: &Job) -> PageSelection {
    let page = job.index("page") as u32 + 1;
    PageSelection {
        ranges: std::iter::once(page..=page).collect(),
        ..PageSelection::default()
    }
}

fn encode(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<Vec<u8>> {
    let target = if job.operation == Operation::Save {
        SaveTarget::Original
    } else {
        SaveTarget::NewFile
    };
    let plan = if job.format.app() == DocumentApp::Table {
        table::save(session, open, target)?
    } else {
        let snapshot = open.snapshot(session)?;
        session.prepare_save(&snapshot, target).map_err(code)?
    };
    match plan {
        eoc::SavePlan::Write(bytes) => Ok(bytes),
        eoc::SavePlan::Unchanged => refuse("nothing_to_save"),
    }
}

fn content(snapshot: &Snapshot) -> Result<String> {
    let model = snapshot.model();
    let mut hash = Sha256::new();
    for &id in model.order() {
        match model.object(id).map_err(code)? {
            Object::Table(sheet) => {
                for ((row, column), _) in sheet.cells() {
                    let value = sheet.value(row, column);
                    hash.update(format!("{row},{column}:{value:?}\n"));
                }
            }
            _ => match EditTarget::Object(id).text(model) {
                Ok(text) => hash.update(format!("{text:?}\n")),
                Err(_) => hash.update("-\n"),
            },
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn facts<const N: usize>(items: [(&str, Value); N]) -> Map<String, Value> {
    items.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

#[derive(Default)]
struct Host {
    session: Session<'static>,
    job: Option<Job>,
    open: Option<Open>,
}

impl Host {
    fn setup(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
        match job.format.app() {
            DocumentApp::Doc => doc::setup(session, open, job),
            DocumentApp::Table => table::setup(session, open, job),
            DocumentApp::Show => show::setup(session, open, job),
        }
    }

    fn act(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
        match job.format.app() {
            DocumentApp::Doc => doc::run(session, open, job),
            DocumentApp::Table => table::run(session, open, job),
            DocumentApp::Show => show::run(session, open, job),
        }
    }

    fn undo_all(session: &Session<'_>, open: &mut Open) -> Result<()> {
        let document = session.document(open.id).map_err(code)?;
        loop {
            let version = document.snapshot().map_err(code)?.version();
            if !document.can_undo(version).map_err(code)? {
                break;
            }
            document.undo(version).map_err(code)?;
        }
        open.caret = None;
        open.show = show::Live::default();
        Ok(())
    }

    /// Everything the scenario places before the clock starts.
    fn prepare(&mut self, message: &Value) -> Result<()> {
        let Some(job) = Job::read(message) else {
            return refuse("request");
        };
        job.check_settings()?;
        if let Some(selected) = job.settings.get("simd").and_then(backend) {
            Kernels::force(selected).map_err(code)?;
        }
        // These states need a reset of the installation or of the machine by the operator.
        if matches!(job.state, State::AfterInstall | State::AfterRestart) {
            return refuse("state");
        }
        let batch = job.operation == Operation::BatchSave;
        if !job.operation.opens() && !batch {
            let path = job
                .inputs
                .first()
                .ok_or(Refusal::Refused("inputs".into()))?;
            let mut open = load(&mut self.session, path, &job)?;
            if job.pass != Pass::First {
                Self::setup(&self.session, &mut open, &job)?;
                Self::act(&self.session, &mut open, &job)?;
                Self::undo_all(&self.session, &mut open)?;
                if job.format.app() == DocumentApp::Table {
                    table::settle(&self.session, &mut open)?;
                }
            }
            if job.pass == Pass::AfterKeyChange {
                table::edit_cells(&self.session, &open, &job.target["key_edits"])?;
            }
            Self::setup(&self.session, &mut open, &job)?;
            if job.operation == Operation::Reopen {
                let bytes = encode(&self.session, &mut open, &job)?;
                commit(&bytes, &job.output)?;
                self.session.close(open.id).map_err(code)?;
            } else {
                self.open = Some(open);
            }
        }
        self.job = Some(job);
        Ok(())
    }

    fn batch(session: &mut Session<'static>, job: &Job) -> Outcome {
        for (index, path) in job.inputs.iter().enumerate() {
            let mut open = load(session, path, job)?;
            let bytes = encode(session, &mut open, job)?;
            commit(&bytes, &numbered(&job.output, index))?;
            session.close(open.id).map_err(code)?;
        }
        Ok(Reply {
            artifact: Some(Artifact::File),
            facts: facts([("completed", json!(job.inputs.len()))]),
            ..Reply::default()
        })
    }

    fn run(&mut self) -> Outcome {
        let Self { session, job, open } = self;
        let job = job.as_ref().ok_or(Refusal::Refused("unprepared".into()))?;
        match job.operation {
            Operation::New => {
                let id = session.create(job.format).map_err(code)?;
                *open = Some(attach(session, id, job)?);
            }
            Operation::Open | Operation::FullyAvailable => {
                let path = job
                    .inputs
                    .first()
                    .ok_or(Refusal::Refused("inputs".into()))?;
                *open = Some(load(session, path, job)?);
            }
            Operation::Reopen => *open = Some(load(session, &job.output, job)?),
            Operation::BatchSave => return Self::batch(session, job),
            Operation::Close => {
                let Some(closing) = open.take() else {
                    return refuse("unprepared");
                };
                let id = closing.id;
                drop(closing);
                session.close(id).map_err(code)?;
                return Ok(Reply {
                    artifact: Some(Artifact::Released),
                    facts: facts([("closed", json!(session.document(id).is_err()))]),
                    ..Reply::default()
                });
            }
            _ => {}
        }
        let Some(open) = open else {
            return refuse("unprepared");
        };
        if matches!(job.operation, Operation::Save | Operation::SaveAs) {
            let bytes = encode(session, open, job)?;
            commit(&bytes, &job.output)?;
            return Ok(Reply {
                artifact: Some(Artifact::File),
                ..Reply::default()
            });
        }
        Self::act(session, open, job)
    }

    /// Checks too slow for the measured interval.
    fn check(&self) -> Outcome {
        let job = self
            .job
            .as_ref()
            .ok_or(Refusal::Refused("unprepared".into()))?;
        let mut found = Map::new();
        let digest = match &self.open {
            Some(open) => {
                let snapshot = open.snapshot(&self.session)?;
                let digest = content(&snapshot)?;
                found.insert("content_sha256".into(), json!(digest));
                found.insert("objects".into(), json!(snapshot.model().order().len()));
                Some(digest)
            }
            None => None,
        };
        match job.operation {
            Operation::Save | Operation::SaveAs => {
                let mut reader = Session::default();
                let id = read(&mut reader, &job.output, job.format.app())?;
                let saved = reader
                    .document(id)
                    .and_then(|d| d.snapshot())
                    .map_err(code)?;
                let same = digest.as_ref() == Some(&content(&saved)?);
                found.insert("reopened_matches".into(), json!(same));
            }
            Operation::ExportPdf => {
                let bytes = fs::read(&job.output).map_err(code)?;
                const PAGE: &[u8] = b"/Type /Page ";
                let valid = bytes.starts_with(b"%PDF-");
                let text = if valid {
                    crate::plain::plain(&bytes)
                } else {
                    Vec::new()
                };
                let pages = text.windows(PAGE.len()).filter(|&w| w == PAGE).count();
                found.insert("pdf_pages".into(), json!(pages));
            }
            Operation::BatchSave => {
                for index in 0..job.inputs.len() {
                    let path = numbered(&job.output, index);
                    read(&mut Session::default(), &path, job.format.app())?;
                }
                found.insert("readable".into(), json!(job.inputs.len()));
            }
            _ => {}
        }
        Ok(Reply {
            facts: found,
            ..Reply::default()
        })
    }

    fn handle(&mut self, message: &Value) -> Outcome {
        match message["do"].as_str() {
            Some("ping") => Ok(Reply::default()),
            // An idle engine has served a document before and holds none now.
            Some("warm") => {
                let kind = message["format"].as_str().and_then(format);
                let kind = kind.ok_or(Refusal::Refused("request".into()))?;
                let id = self.session.create(kind).map_err(code)?;
                self.session.close(id).map_err(code)?;
                Ok(Reply::default())
            }
            Some("prepare") => self.prepare(message).map(|()| Reply::default()),
            Some("run") => {
                let mut reply = self.run()?;
                if self
                    .job
                    .as_ref()
                    .is_some_and(|j| j.settings.contains_key("simd"))
                {
                    let active = Kernels::active();
                    let paths = Operator::ALL.map(|o| format!("{o:?}={:?}", active.path(o)));
                    reply.path.insert("simd".into(), json!(paths.join(" ")));
                }
                Ok(reply)
            }
            Some("check") => self.check(),
            _ => refuse("request"),
        }
    }
}

pub fn numbered(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    name.into()
}

pub fn serve(input: impl BufRead, mut output: impl io::Write) -> io::Result<()> {
    let mut host = Host::default();
    for line in input.lines() {
        let message = serde_json::from_str(&line?)?;
        write(&mut output, &host.handle(&message))?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests;
