use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroU32;

use crate::model::{
    CalculatedValue, CellAddress, DocumentId, Model, ModelError, Object, ObjectId, Place,
    PlaceholderKind, Shape, SlideId, SlideObjectLayer, Snapshot,
};
use crate::query::holds_blocks;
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
    /// Omitted from the presentation, including by a hidden page or enclosing group.
    pub hidden: bool,
    /// Effective geometry restrictions. Text actions follow the content permissions.
    pub lock_position: bool,
    pub lock_size: bool,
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
            hidden: false,
            lock_position: false,
            lock_size: false,
            actions: Vec::new(),
        }
    }
}

fn chart_source(model: &Model, id: ObjectId) -> Result<bool, ModelError> {
    if !matches!(model.object(id)?, Object::Table(_)) {
        return Ok(false);
    }
    if model.slides().is_empty() {
        return Ok(model.sheet(id).is_none() && matches!(model.place(id)?, Place::ChartData(_)));
    }
    Ok(model.slide_of(id)?.is_some() && model.slide_frame(id)?.is_none())
}

fn enclosing(first: DeviceRect, second: DeviceRect) -> DeviceRect {
    let x = first.x.min(second.x);
    let y = first.y.min(second.y);
    DeviceRect {
        x,
        y,
        width: (first.x + first.width).max(second.x + second.width) - x,
        height: (first.y + first.height).max(second.y + second.height) - y,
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
    fn include(&mut self, target: EditTarget) -> Result<bool, ModelError> {
        target.check(self.snapshot.model())?;
        if chart_source(self.snapshot.model(), target.object())? {
            return Ok(false);
        }
        if let EditTarget::Cell(at) = target {
            self.extra_cells
                .entry(at.table)
                .or_default()
                .insert((at.row, at.column));
        }
        Ok(true)
    }

    fn slide(
        &mut self,
        slide: SlideId,
        layers: &[SlideObjectLayer],
        root: SemanticId,
        nodes: &mut Vec<SemanticNode>,
    ) -> Result<(), ModelError> {
        let model = self.snapshot.model();
        let page = nodes.len();
        let mut node = SemanticNode::new(SemanticId::Slide(slide), Some(root), Role::Slide);
        node.hidden = model.slide_hidden(slide)?;
        nodes.push(node);
        let mut groups = HashMap::new();
        let mut members = Vec::new();
        for layer in layers {
            let id = layer.id;
            if chart_source(model, id)? {
                continue;
            }
            let (parent, hidden_group, derive_bounds) = match layer.parent {
                Some(group) => *groups.get(&group).ok_or(ModelError::InvalidLocation)?,
                None => (page, false, false),
            };
            let index = nodes.len();
            let supplied = self.bounds.contains_key(&EditTarget::Object(id));
            self.object(id, nodes[parent].id, nodes)?;
            let settings = model.slide_object_settings(id)?;
            if nodes[index].name.is_empty() {
                nodes[index].name.clone_from(&settings.name);
            }
            let concealed = settings.hidden || hidden_group;
            if nodes[index].role == Role::Group {
                groups.insert(id, (index, concealed, !supplied));
            }
            if parent != page {
                members.push((parent, index, derive_bounds));
            }
            let hidden = settings.hidden || nodes[parent].hidden;
            let lock_position = settings.lock_position || nodes[parent].lock_position;
            let lock_size = settings.lock_size || nodes[parent].lock_size;
            for node in &mut nodes[index..] {
                node.hidden = hidden;
                node.lock_position = lock_position;
                node.lock_size = lock_size;
            }
            if nodes[page].name.is_empty()
                && nodes[index].role == Role::TextBox
                && !concealed
                && model
                    .box_design(id)?
                    .and_then(|d| d.placeholder)
                    .is_some_and(|p| {
                        matches!(
                            p.kind,
                            PlaceholderKind::Title | PlaceholderKind::CenterTitle
                        )
                    })
            {
                nodes[page].name = EditTarget::Object(id).text(model)?.trim().to_owned();
            }
        }
        // Moving or resizing a group also moves or resizes its locked descendants.
        for (parent, index, derive_bounds) in members.into_iter().rev() {
            let (previous, current) = nodes.split_at_mut(index);
            let group = &mut previous[parent];
            let member = &current[0];
            group.lock_position |= member.lock_position;
            group.lock_size |= member.lock_size;
            if derive_bounds && let Some(area) = member.bounds.iter().copied().reduce(enclosing) {
                if let Some(first) = group.bounds.first_mut() {
                    *first = enclosing(*first, area);
                } else {
                    group.bounds.push(area);
                }
            }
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
        let own_text = match target {
            // The paragraphs in the cell carry its text.
            EditTarget::Cell(at) => !holds_blocks(self.snapshot.model(), at),
            EditTarget::Object(_) => {
                matches!(role, Role::Paragraph | Role::Heading(_) | Role::TextBox)
            }
        };
        if own_text {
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
                Shape::TextBox(_) | Shape::StoryBox(_) => Role::TextBox,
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
            cells.extend(table.stories().map(|(address, _)| address));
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
                    .or_else(|| {
                        let stored = model.formula_cache(at)?;
                        let left = matches!(self.snapshot.checked_result(at), Ok(None));
                        (!left).then(|| CellValue::Cached(stored.clone()))
                    });
                let holder = cell.id;
                nodes.push(cell);
                for &block in table.story(row, column) {
                    self.object(block, holder, nodes)?;
                }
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
        let mut reader = Reader {
            snapshot: &snapshot,
            focus: None,
            selected: HashSet::new(),
            bounds: HashMap::new(),
            extra_cells: BTreeMap::new(),
        };
        for target in view.selected_targets() {
            if reader.include(target)? {
                reader.selected.insert(target);
            }
        }
        reader.focus = view
            .selection
            .active()
            .filter(|target| view.focused() && reader.selected.contains(target));
        for &(target, rect) in layout {
            rect.validate()?;
            if reader.include(target)? {
                reader
                    .bounds
                    .entry(target)
                    .or_default()
                    .extend(key.viewport.device_bounds(rect));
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
        document.focused = view.focused() && reader.focus.is_none();
        document.bounds.push(DeviceRect {
            x: 0,
            y: 0,
            width: key.viewport.width(),
            height: key.viewport.height(),
        });
        let mut nodes = vec![document];
        if model.slides().is_empty() {
            for &id in model.order() {
                reader.object(id, root, &mut nodes)?;
            }
        } else {
            let pages = model.slide_layers_by_page()?;
            for &id in model.slides() {
                let layers = pages.get(&id).ok_or(ModelError::MissingSlide(id))?;
                reader.slide(id, layers, root, &mut nodes)?;
            }
        }
        let mut selection = view.selection.resolve(&snapshot)?;
        if !model.slides().is_empty() {
            selection.retain(|range| reader.selected.contains(&range.target));
        }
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
        let snapshot = self.checked_snapshot(frame.version)?;
        target.check(snapshot.model())?;
        if chart_source(snapshot.model(), target.object())? {
            return Err(RenderError::InvalidSelection);
        }
        self.select_targets(view, frame.version, &[target])?;
        view.set_focused(true);
        Ok(())
    }
}
