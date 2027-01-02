use super::{
    Availability, Basis, Cause, ClipHtml, ClipRtf, Clipboard, Desk, Geometry, Hit, Refused, Result,
    SearchFor, ViewReport, actions, describe,
};
use crate::model::{
    CellAddress, CellRange, ChangeSet, DocumentId, Model, ModelError, Object, ObjectId, Shape,
    SlideId,
};
use crate::render::DevicePoint;
use crate::{
    Action, Boundary, CompositionId, EditTarget, Input, QueryError, Region, ReviewItem, Search,
    SelectionFormat, Session, TextRange,
};

/// A read of one document version. It changes nothing and may be asked again.
#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    Info,
    /// The changes that led to the current version.
    Changes,
    /// Up to `count` objects of the body in document order. `Blocks` lists those in table cells.
    Objects {
        first: usize,
        count: usize,
    },
    /// One object of the body or of a table cell. Its `cell` names the cell that holds it.
    Object(ObjectId),
    /// What a table cell owns, in reading order. Empty for a cell with plain text.
    Blocks(CellAddress),
    Text(EditTarget),
    Slides,
    View(u64),
    Actions(u64),
    SelectedText(u64),
    SelectionFormat(Vec<EditTarget>),
    Find(SearchFor),
    Region(CellRange),
    /// Revisions in body order, followed by every comment thread.
    ReviewItems,
    /// Where a candidate window belongs in the text of a view's composition.
    ImeAnchor {
        view: u64,
        id: CompositionId,
    },
    /// A clip as bytes for the session of another process, up to `MAX_CLIP_BYTES`.
    /// A clip does not change, so these hold for every document version.
    ClipPackage(u64),
    /// The plain text of a clip, with tabs between cells.
    ClipText(u64),
    /// The original bytes of one picture of a clip.
    ClipPicture {
        clip: u64,
        index: usize,
    },
    /// A clip for other programs, in the two formats that keep its look.
    ClipHtml(u64),
    ClipRtf(u64),
    /// Carets and selections of a view in its window.
    Geometry(u64),
    /// Lays out pages up to `through` and counts them. Short steps let typing go on in between.
    Pages {
        view: u64,
        through: u32,
    },
    /// What lies under a device pixel of a view's window.
    Hit {
        view: u64,
        point: DevicePoint,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub basis: Basis,
    pub query: Query,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub version: super::Revision,
    /// `None` for a document built from a model instead of a file format.
    pub input: Option<Input>,
    pub saved_revision: u64,
    pub modified: bool,
    pub read_only: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Units read from the file and units it has, when the document came from one.
    pub loaded: Option<(usize, usize)>,
    pub objects: usize,
    pub slides: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObjectKind {
    Paragraph {
        bytes: usize,
    },
    Table {
        rows: u32,
        columns: u32,
        /// The sheet's name when the table is a worksheet.
        sheet: Option<String>,
    },
    Chart,
    Equation,
    Drawing {
        /// Bytes of a text box. Other shapes hold no text of their own.
        text: Option<usize>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectInfo {
    pub id: ObjectId,
    pub slide: Option<SlideId>,
    /// The table cell that holds this object directly.
    pub cell: Option<CellAddress>,
    pub kind: ObjectKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlideInfo {
    pub id: SlideId,
    pub hidden: bool,
    pub notes: String,
}

/// How far the pages of a view are laid out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PageCount {
    /// Pages that later text cannot change.
    pub confirmed: u32,
    /// Known once the whole document is laid out.
    pub total: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Info(Info),
    Changes(ChangeSet),
    Objects(Vec<ObjectInfo>),
    Text(String),
    Slides(Vec<SlideInfo>),
    View(ViewReport),
    Actions(Vec<(Action, Availability)>),
    SelectedText(Vec<String>),
    SelectionFormat(SelectionFormat),
    Found(Vec<TextRange>),
    Region(Region),
    ImeAnchor { target: EditTarget, at: Boundary },
    Geometry(Geometry),
    Hit(Option<Hit>),
    Picture(Vec<u8>),
    ClipPackage(Vec<u8>),
    ClipHtml(ClipHtml),
    ClipRtf(ClipRtf),
    Pages(PageCount),
    ReviewItems(Vec<ReviewItem>),
}

fn object(model: &Model, id: ObjectId) -> std::result::Result<ObjectInfo, ModelError> {
    let kind = match model.object(id)? {
        Object::Paragraph(text) => ObjectKind::Paragraph { bytes: text.len() },
        Object::Table(table) => ObjectKind::Table {
            rows: table.rows(),
            columns: table.columns(),
            sheet: model.sheet(id).map(|sheet| sheet.name.clone()),
        },
        Object::Chart(_) => ObjectKind::Chart,
        Object::Equation(_) => ObjectKind::Equation,
        Object::Drawing(drawing) => ObjectKind::Drawing {
            text: match &drawing.shape {
                Shape::TextBox(text) => Some(text.len()),
                _ => None,
            },
        },
    };
    Ok(ObjectInfo {
        id,
        slide: model.slide_of(id)?,
        cell: model.cell_of(id),
        kind,
    })
}

impl Desk {
    /// Answers from exactly the version the question names.
    pub fn ask(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        clipboard: &Clipboard,
        question: &Question,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Answer> {
        let document = session.document(id)?;
        let current = document.snapshot()?.version();
        let expected = match question.query {
            Query::ClipPackage(_)
            | Query::ClipText(_)
            | Query::ClipPicture { .. }
            | Query::ClipHtml(_)
            | Query::ClipRtf(_) => current,
            _ => question.basis.version(current),
        };
        let snapshot = document.checked_snapshot(expected)?;
        let model = snapshot.model();
        Ok(match &question.query {
            Query::Info => {
                let info = session.document_info(id)?;
                Answer::Info(Info {
                    version: info.version.into(),
                    input: info.input,
                    saved_revision: info.saved_revision,
                    modified: info.modified,
                    read_only: document.is_read_only(),
                    can_undo: document.can_undo(expected)?,
                    can_redo: document.can_redo(expected)?,
                    loaded: info
                        .loading
                        .map(|progress| (progress.body.loaded, progress.body.total)),
                    objects: model.order().len(),
                    slides: model.slides().len(),
                })
            }
            Query::Changes => Answer::Changes(snapshot.changes().clone()),
            Query::Objects { first, count } => {
                let objects = model.order().iter().skip(*first).take(*count);
                Answer::Objects(
                    objects
                        .map(|&id| object(model, id))
                        .collect::<std::result::Result<_, _>>()?,
                )
            }
            Query::Object(id) => Answer::Objects(vec![object(model, *id)?]),
            Query::Blocks(cell) => {
                let blocks = model.story(*cell)?.iter();
                Answer::Objects(
                    blocks
                        .map(|&id| object(model, id))
                        .collect::<std::result::Result<_, _>>()?,
                )
            }
            Query::Text(target) => {
                Answer::Text(crate::model::halves::visible(target.text(model)?).into_owned())
            }
            Query::Slides => {
                let slides = model.slides().iter().map(|&id| {
                    Ok(SlideInfo {
                        id,
                        hidden: model.slide_hidden(id)?,
                        notes: model.slide_notes(id)?.to_owned(),
                    })
                });
                Answer::Slides(slides.collect::<std::result::Result<_, ModelError>>()?)
            }
            Query::View(number) => Answer::View(describe(session, *number, self.view(*number)?)?),
            Query::Actions(number) => {
                Answer::Actions(actions(session, self.view(*number)?, expected))
            }
            Query::SelectedText(number) => {
                Answer::SelectedText(session.selected_text(self.view(*number)?)?)
            }
            Query::SelectionFormat(targets) => {
                Answer::SelectionFormat(session.selection_format(expected, targets)?)
            }
            Query::Find(search) => {
                let compiled = Search::new(&search.pattern, search.options)?;
                Answer::Found(session.find_text(
                    expected,
                    &compiled,
                    search.scope.clone(),
                    cancelled,
                )?)
            }
            Query::Region(range) => Answer::Region(session.region(expected, *range)?.value),
            Query::ReviewItems => Answer::ReviewItems(session.review_items(expected)?.value),
            Query::ImeAnchor { view, id } => {
                let (target, at) = session.ime_anchor(self.view(*view)?, *id)?;
                Answer::ImeAnchor { target, at }
            }
            Query::Pages { view, through } => {
                Answer::Pages(self.count_pages(session, *view, *through, snapshot, cancelled)?)
            }
            Query::ClipPackage(clip) => Answer::ClipPackage(clipboard.package(session, *clip)?),
            Query::ClipHtml(clip) => Answer::ClipHtml(clipboard.html(*clip)?),
            Query::ClipRtf(clip) => Answer::ClipRtf(clipboard.rtf(*clip)?),
            Query::ClipText(clip) => Answer::Text(session.clip_text(clipboard.clip(*clip)?)?),
            Query::ClipPicture { clip, index } => {
                let pictures = session.clip_pictures(clipboard.clip(*clip)?)?;
                let picture = pictures.get(*index).ok_or(ModelError::InvalidLocation)?;
                Answer::Picture(picture.to_vec())
            }
            Query::Geometry(view) => {
                Answer::Geometry(self.geometry(session, id, *view, cancelled)?)
            }
            Query::Hit { view, point } => {
                Answer::Hit(self.hit(session, id, *view, *point, cancelled)?)
            }
        })
    }
}

impl From<QueryError> for Refused {
    fn from(error: QueryError) -> Self {
        match error {
            QueryError::Model(error) => error.into(),
            QueryError::Pagination(error) => error.into(),
            QueryError::Calculating | QueryError::NotCalculated => Cause::Calculation.into(),
        }
    }
}

impl From<crate::FileError> for Refused {
    fn from(error: crate::FileError) -> Self {
        super::Cause::File(error).into()
    }
}
