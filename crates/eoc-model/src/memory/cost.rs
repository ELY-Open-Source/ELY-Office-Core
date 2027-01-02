use super::BlockKey;
use crate::{ChangeSet, Entry, Equation, MediaSource, Model, Object, ObjectId, Shape, SlideMedia};

/// Logical bytes of a model or of its changed parts. Large immutable blocks are listed separately.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Cost {
    pub bytes: u64,
    pub blocks: Vec<(BlockKey, u64)>,
}

impl Cost {
    pub fn add(&mut self, bytes: usize) {
        self.bytes += bytes as u64;
    }

    pub fn block(&mut self, address: usize, bytes: usize) {
        self.blocks
            .push((BlockKey::Address(address, bytes), bytes as u64));
    }

    fn data(&mut self, bytes: &[u8]) {
        self.block(bytes.as_ptr() as usize, bytes.len());
    }

    fn slice<T>(&mut self, items: &[T]) {
        self.add(size_of_val(items));
    }

    fn equation(&mut self, root: &Equation) {
        let mut pending = vec![root];
        while let Some(value) = pending.pop() {
            self.add(size_of::<Equation>());
            match value {
                Equation::Atom(text) | Equation::Styled { text, .. } => self.add(text.len()),
                Equation::Delimiter { open, close, .. } => self.add(open.len() + close.len()),
                _ => {}
            }
            pending.extend(value.children());
        }
    }

    fn media(&mut self, media: &SlideMedia) {
        self.add(size_of::<SlideMedia>());
        match &media.source {
            MediaSource::Embedded { bytes, .. } => self.data(bytes),
            MediaSource::Part { name: link, .. }
            | MediaSource::Relative(link)
            | MediaSource::Absolute(link)
            | MediaSource::Online(link)
            | MediaSource::Missing(link) => self.add(link.len()),
        }
        for caption in &media.captions {
            self.data(&caption.webvtt);
        }
    }

    fn entry(&mut self, entry: &Entry, other: Option<&Entry>) {
        self.add(size_of::<Entry>());
        self.add(size_of_val(&*entry.object));
        match entry.object.as_ref() {
            Object::Paragraph(text) => self.add(text.len()),
            Object::Table(table) => {
                let other = other.and_then(|e| match e.object.as_ref() {
                    Object::Table(table) => Some(table),
                    _ => None,
                });
                table.cost(other, self);
            }
            Object::Chart(chart) => {
                self.add(chart.title.len());
                self.add(size_of::<crate::ChartLook>() + 4 * size_of::<crate::AxisLook>());
                self.add(chart.look.language.as_ref().map_or(0, String::len));
                for series in &chart.series {
                    self.add(series.look.points.len() * size_of::<(u32, crate::PointLook)>());
                }
                self.slice(&chart.series);
            }
            Object::Equation(value) => self.equation(value),
            Object::Drawing(drawing) => match &drawing.shape {
                Shape::Path(path) => self.slice(&path.segments),
                Shape::Group(members) => self.slice(members),
                Shape::TextBox(text) => self.add(text.len()),
                Shape::StoryBox(frame) => self.slice(&frame.blocks),
                Shape::Picture(picture) => {
                    self.add(picture.alt_text.len());
                    self.data(picture.data.bytes());
                }
                Shape::Rectangle | Shape::Ellipse | Shape::Connector { .. } => {}
            },
        }
        self.slice(entry.runs.ranges());
        if let Some(properties) = &entry.properties {
            self.add(size_of_val(&**properties));
            self.slice(&properties.breaks);
            self.slice(&properties.controls);
            self.slice(&properties.references);
            self.slice(&properties.characters);
        }
        if let Some(revisions) = &entry.revisions {
            self.slice(revisions);
        }
        if let Some(decided) = &entry.decided {
            self.slice(decided);
        }
        if let Some(joined) = &entry.joined {
            self.slice(joined);
        }
        if let Some(divided) = &entry.divided {
            self.add(divided.size());
        }
        if let Some(formats) = &entry.formats {
            self.slice(formats);
        }
        if let Some(sizes) = &entry.equation_sizes {
            self.slice(sizes);
        }
        if let Some(media) = &entry.slide_media {
            self.media(media);
        }
    }
}

impl Model {
    fn index_bytes(&self) -> usize {
        self.order.len() * size_of::<ObjectId>()
            + self.incoming.len() * size_of::<(ObjectId, ObjectId)>()
            + self.owners.len() * size_of::<(ObjectId, crate::story::Owner)>()
            + self.chart_tables.len() * size_of::<(ObjectId, ObjectId)>()
            + self.formula_cache.len()
                * size_of::<(crate::CellAddress, Option<crate::CalculatedValue>)>()
            + self.stale_caches.len() * size_of::<crate::CellAddress>()
            + self.fonts.len()
                * size_of::<(crate::diagnostics::FontKey, crate::diagnostics::FontRuns)>()
            + self.cell_fonts.len() * size_of::<std::sync::Arc<str>>()
            + self
                .guarded_parts()
                .map(|(_, part)| size_of_val(part) + size_of_val(part.members.as_slice()))
                .sum::<usize>()
            + self
                .defined_names()
                .map(|n| size_of_val(n) + n.name.len() + n.formula.len())
                .sum::<usize>()
            + self
                .kept_pivots()
                .iter()
                .map(|kept| kept.bytes() + kept.cache.as_ref().map_or(0, |cache| cache.bytes()))
                .sum::<usize>()
            + self
                .slicer_gaps
                .iter()
                .map(|(cache, items)| cache.len() + size_of_val(&items[..]))
                .sum::<usize>()
            + self
                .workbook_links()
                .filter_map(|(slot, _)| self.linked_cells(slot))
                .flat_map(|sheets| sheets.values())
                .map(|cells| cells.len() * size_of::<((u32, u32), crate::CalculatedValue)>())
                .sum::<usize>()
    }

    fn external_cost(&self, id: crate::ExternalId, cost: &mut Cost) {
        if let Some(Some(data)) = self.external.get(&id) {
            cost.data(data);
        }
    }

    fn comment_cost(&self, id: crate::CommentId, cost: &mut Cost) {
        if let Some(comment) = self.comments.by_id.get(&id) {
            cost.add(size_of_val(&**comment) + comment.author.len() + comment.text.len());
        }
        if let Some(thread) = self.comments.threads.get(&id) {
            for reply in &thread.replies {
                cost.add(size_of_val(reply) + reply.author.len() + reply.text.len());
            }
        }
    }

    /// Repeated text counts by use. Theme and slide design settings are not itemized.
    pub(crate) fn cost(&self) -> Cost {
        let mut cost = Cost::default();
        cost.add(size_of::<Self>() + self.index_bytes());
        cost.add(self.styles.len() * size_of::<(crate::StyleId, crate::Style)>());
        for entry in self.objects.values() {
            cost.entry(entry, None);
        }
        for &id in self.external.keys() {
            self.external_cost(id, &mut cost);
        }
        for &id in self.comments.by_id.keys() {
            self.comment_cost(id, &mut cost);
        }
        cost
    }

    /// The parts of this model that the changes replaced in, or added to, the other version.
    pub(crate) fn changed_cost(&self, other: &Self, changes: &ChangeSet) -> Cost {
        let mut cost = Cost::default();
        let index = self.index_bytes();
        cost.add(index - index.min(other.index_bytes()));
        for id in &changes.styles {
            if self.styles.contains_key(id) {
                cost.add(size_of::<(crate::StyleId, crate::Style)>());
            }
        }
        for id in changes
            .inserted
            .iter()
            .chain(&changes.updated)
            .chain(&changes.removed)
        {
            if let Some(entry) = self.objects.get(id) {
                cost.entry(entry, other.objects.get(id));
            }
        }
        for &id in &changes.external {
            self.external_cost(id, &mut cost);
        }
        for &id in &changes.comments {
            self.comment_cost(id, &mut cost);
        }
        cost
    }
}
