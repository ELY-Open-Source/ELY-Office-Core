use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroU32;

use crate::model::{
    CalculatedValue, CellAddress, DocumentId, ModelError, Object, ObjectId, Shape, SlideId,
    Snapshot,
};
use crate::render::{DeviceRect, DisplayList, FrameKey, Rect, RenderError, Target};
use crate::{EditTarget, Session, TextRange, View, text};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SemanticId {
    Document(DocumentId),
    Slide(SlideId),
    Target(EditTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Document,
    Heading(NonZeroU32),
    Paragraph,
    Slide,
    Table { rows: u32, columns: u32 },
    Cell { rows: u32, columns: u32 },
    TextBox,
    Image,
    Shape,
    Connector,
    Group,
    Chart,
    Equation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticAction {
    Focus,
    SelectText,
    ReplaceText,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Cached(CalculatedValue),
    Calculated(CalculatedValue),
}

#[derive(Debug)]
pub struct SemanticNode {
    pub id: SemanticId,
    pub parent: Option<SemanticId>,
    pub role: Role,
    pub name: String,
    pub text: Option<TextRange>,
    pub value: Option<CellValue>,
    pub bounds: Vec<DeviceRect>,
    pub selected: bool,
    pub focused: bool,
    pub actions: Vec<SemanticAction>,
}

#[derive(Debug)]
pub struct Semantics {
    pub frame: FrameKey,
    /// Parents precede children. Siblings follow document reading order.
    pub nodes: Vec<SemanticNode>,
    pub selection: Vec<TextRange>,
}

impl SemanticNode {
    fn new(id: SemanticId, parent: Option<SemanticId>, role: Role) -> Self {
        Self {
            id,
            parent,
            role,
            name: String::new(),
            text: None,
            value: None,
            bounds: Vec::new(),
            selected: false,
            focused: false,
            actions: Vec::new(),
        }
    }
}

struct Reader<'a> {
    snapshot: &'a Snapshot,
    focus: Option<EditTarget>,
    selected: HashSet<EditTarget>,
    bounds: HashMap<EditTarget, Vec<DeviceRect>>,
    extra_cells: BTreeMap<ObjectId, BTreeSet<(u32, u32)>>,
}

impl Reader<'_> {
    fn include(&mut self, target: EditTarget) -> Result<(), ModelError> {
        target.check(self.snapshot.model())?;
        if let EditTarget::Cell(at) = target {
            self.extra_cells
                .entry(at.table)
                .or_default()
                .insert((at.row, at.column));
        }
        Ok(())
    }

    fn node(
        &mut self,
        target: EditTarget,
        parent: SemanticId,
        role: Role,
    ) -> Result<SemanticNode, ModelError> {
        let mut node = SemanticNode::new(SemanticId::Target(target), Some(parent), role);
        node.focused = self.focus == Some(target);
        node.selected = self.selected.contains(&target);
        node.bounds = self.bounds.remove(&target).unwrap_or_default();
        node.actions.push(SemanticAction::Focus);
        if matches!(
            role,
            Role::Paragraph | Role::Heading(_) | Role::Cell { .. } | Role::TextBox
        ) {
            let value = target.text(self.snapshot.model())?;
            node.name = value.to_owned();
            let mut stops = text::boundaries(value);
            let anchor = stops.next().ok_or(ModelError::InvalidLocation)?;
            node.text = Some(TextRange {
                target,
                anchor,
                focus: stops.last().unwrap_or(anchor),
            });
            node.actions.push(SemanticAction::SelectText);
            match self.snapshot.model().check_edit_target(target) {
                Ok(()) => node.actions.push(SemanticAction::ReplaceText),
                Err(ModelError::Restricted { .. } | ModelError::ReadOnly) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(node)
    }

    fn object(
        &mut self,
        id: ObjectId,
        parent: SemanticId,
        nodes: &mut Vec<SemanticNode>,
    ) -> Result<(), ModelError> {
        let model = self.snapshot.model();
        let object = model.object(id)?;
        let role = match object {
            Object::Paragraph(_) => model
                .resolved_paragraph(id)?
                .0
                .heading_level
                .map_or(Role::Paragraph, Role::Heading),
            Object::Drawing(d) => match d.shape {
                Shape::Picture(_) => Role::Image,
                Shape::TextBox(_) => Role::TextBox,
                Shape::Connector { .. } => Role::Connector,
                Shape::Rectangle | Shape::Ellipse | Shape::Path(_) => Role::Shape,
                Shape::Group(_) => Role::Group,
            },
            Object::Table(t) => Role::Table {
                rows: t.rows(),
                columns: t.columns(),
            },
            Object::Chart(_) => Role::Chart,
            Object::Equation(_) => Role::Equation,
        };
        let mut node = self.node(EditTarget::Object(id), parent, role)?;
        match object {
            Object::Drawing(d) => {
                if let Shape::Picture(p) = &d.shape {
                    node.name.clone_from(&p.alt_text);
                }
            }
            Object::Chart(chart) => node.name.clone_from(&chart.title),
            _ => {}
        }
        let parent = node.id;
        nodes.push(node);
        if let Object::Table(table) = object {
            let mut cells = self.extra_cells.remove(&id).unwrap_or_default();
            cells.extend(table.cells().map(|(address, _)| address));
            for (row, column) in cells {
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let (rows, columns) = table
                    .cell(row, column)
                    .map_or((1, 1), |c| (c.row_span, c.column_span));
                let mut cell =
                    self.node(EditTarget::Cell(at), parent, Role::Cell { rows, columns })?;
                cell.value = self
                    .snapshot
                    .confirmed_result(at)
                    .cloned()
                    .map(CellValue::Calculated)
                    .or_else(|| model.formula_cache(at).cloned().map(CellValue::Cached));
                nodes.push(cell);
            }
        }
        Ok(())
    }
}

impl Session<'_> {
    /// Layout supplies visible text, cell and object rectangles in document EMUs for this frame.
    pub fn semantics(
        &self,
        view: &View,
        frame: &DisplayList,
        layout: &[(EditTarget, Rect)],
    ) -> Result<Semantics, RenderError> {
        let key = frame.key();
        self.check_frame(view, key)?;
        let snapshot = self.checked_snapshot(key.version)?;
        let model = snapshot.model();
        let selected: HashSet<_> = view.selected_targets().into_iter().collect();
        let focus = view.selection.active().filter(|_| view.focused());
        let mut reader = Reader {
            snapshot: &snapshot,
            focus,
            selected: HashSet::new(),
            bounds: HashMap::new(),
            extra_cells: BTreeMap::new(),
        };
        for &target in &selected {
            reader.include(target)?;
        }
        reader.selected = selected;
        for &(target, rect) in layout {
            rect.validate()?;
            reader.include(target)?;
            if let Some(area) = key.viewport.device_bounds(rect) {
                reader.bounds.entry(target).or_default().push(area);
            }
        }
        let explicit: HashSet<_> = layout.iter().map(|&(target, _)| target).collect();
        for command in frame.commands() {
            if let Target::Drawing(id) = command.target {
                let target = EditTarget::Object(id);
                if !explicit.contains(&target)
                    && let Some(area) = command.device_bounds(key.viewport)
                {
                    reader.bounds.entry(target).or_default().push(area);
                }
            }
        }
        let root = SemanticId::Document(view.document());
        let mut document = SemanticNode::new(root, None, Role::Document);
        document.focused = view.focused() && focus.is_none();
        document.bounds.push(DeviceRect {
            x: 0,
            y: 0,
            width: key.viewport.width(),
            height: key.viewport.height(),
        });
        let mut nodes = vec![document];
        let mut pages = HashMap::<SlideId, Vec<ObjectId>>::new();
        for &id in model.order() {
            if let Some(page) = model.slide_of(id)? {
                pages.entry(page).or_default().push(id);
            } else {
                reader.object(id, root, &mut nodes)?;
            }
        }
        for &id in model.slides() {
            let slide = SemanticId::Slide(id);
            nodes.push(SemanticNode::new(slide, Some(root), Role::Slide));
            for object in pages.remove(&id).into_iter().flatten() {
                reader.object(object, slide, &mut nodes)?;
            }
        }
        let selection = view.selection.resolve(&snapshot)?;
        self.check_frame(view, key)?;
        Ok(Semantics {
            frame: key,
            nodes,
            selection,
        })
    }

    pub fn focus_target(
        &self,
        view: &mut View,
        frame: FrameKey,
        target: EditTarget,
    ) -> Result<(), RenderError> {
        self.check_frame(view, frame)?;
        self.select_targets(view, frame.version, &[target])?;
        view.set_focused(true);
        Ok(())
    }
}
