//! Joins paragraphs with everything that belongs to their text.

use std::ops::Range;

use crate::{
    Break, CharacterStyle, ContentControl, EditTarget, Format, Model, ModelError, Object, ObjectId,
    ParagraphPlace, ParagraphProperties, Place, ReferenceKind, TextFormat, TextReference,
    Transaction, UnreadPlace, review,
};

type Result<T> = std::result::Result<T, ModelError>;

fn length(model: &Model, id: ObjectId) -> Result<usize> {
    Ok(EditTarget::Object(id).text(model)?.len())
}

pub(crate) fn pictures(model: &Model, paragraph: ObjectId) -> Result<Vec<(ObjectId, usize)>> {
    let mut found = Vec::new();
    for id in model.dependents(paragraph)? {
        if let Some((owner, at)) = model.picture_anchor(id)?
            && owner == paragraph
        {
            found.push((id, at));
        }
    }
    found.sort_unstable_by_key(|&(id, at)| (at, id));
    Ok(found)
}

/// What belongs to the text of a paragraph, with places counted from its start.
pub(crate) struct Piece {
    text: String,
    formats: Vec<TextFormat>,
    characters: Vec<CharacterStyle>,
    references: Vec<TextReference>,
    controls: Vec<ContentControl>,
    breaks: Vec<(usize, Break)>,
}

impl Piece {
    /// Text with its marks from a byte on. Links go on behind it, other ranges must not cross it.
    pub(crate) fn behind(model: &Model, id: ObjectId, at: usize) -> Result<Self> {
        let text = EditTarget::Object(id).text(model)?;
        let props = model.paragraph_properties(id)?;
        let part = |bytes: &Range<usize>| {
            (bytes.end > at).then(|| bytes.start.max(at) - at..bytes.end - at)
        };
        let crosses = |bytes: &Range<usize>| bytes.start < at && bytes.end > at;
        if props.controls.iter().any(|c| crosses(&c.bytes))
            || (props.references.iter())
                .any(|r| crosses(&r.bytes) && matches!(r.kind, ReferenceKind::Field(_)))
        {
            return Err(ModelError::InvalidLocation);
        }
        // A mark without text belongs to the letter before it.
        let moves = |bytes: &Range<usize>| {
            if at == 0 {
                Some(bytes.clone())
            } else {
                part(bytes)
            }
        };
        Ok(Self {
            text: text[at..].to_owned(),
            formats: (model.text_formats(id)?.iter())
                .filter_map(|run| {
                    Some(TextFormat {
                        bytes: part(&run.bytes)?,
                        format: run.format.clone(),
                    })
                })
                .collect(),
            characters: (props.characters.iter())
                .filter_map(|span| {
                    Some(CharacterStyle {
                        bytes: part(&span.bytes)?,
                        style: span.style,
                    })
                })
                .collect(),
            references: (props.references.iter())
                .filter(|r| {
                    // A bookmark stays where it starts.
                    !crosses(&r.bytes) || matches!(r.kind, ReferenceKind::Hyperlink(_))
                })
                .filter_map(|r| {
                    Some(TextReference {
                        bytes: moves(&r.bytes)?,
                        kind: r.kind.clone(),
                    })
                })
                .collect(),
            controls: (props.controls.iter())
                .filter_map(|c| {
                    Some(ContentControl {
                        bytes: moves(&c.bytes)?,
                        ..c.clone()
                    })
                })
                .collect(),
            breaks: (props.breaks.iter())
                .filter(|(byte, _)| *byte >= at)
                .map(|&(byte, kind)| (byte - at, kind))
                .collect(),
        })
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Adds the marks to those of a paragraph that now ends with this text.
    pub(crate) fn marks(self, props: &mut ParagraphProperties, at: usize) -> Vec<TextFormat> {
        let moved = |bytes: Range<usize>| bytes.start + at..bytes.end + at;
        (props.characters).extend(self.characters.into_iter().map(|s| CharacterStyle {
            bytes: moved(s.bytes),
            ..s
        }));
        (props.references).extend(self.references.into_iter().map(|r| TextReference {
            bytes: moved(r.bytes),
            ..r
        }));
        (props.controls).extend(self.controls.into_iter().map(|c| ContentControl {
            bytes: moved(c.bytes),
            ..c
        }));
        (props.breaks).extend(
            self.breaks
                .into_iter()
                .map(|(byte, kind)| (byte + at, kind)),
        );
        let formats = self.formats.into_iter();
        formats
            .map(|run| TextFormat {
                bytes: moved(run.bytes),
                ..run
            })
            .collect()
    }
}

impl Model {
    fn can_restructure(&self, id: ObjectId) -> Result<()> {
        self.check_edit_target(EditTarget::Object(id))?;
        review::check_structure(self.entry(id)?)?;
        self.paragraph_properties(id)?.locked(id)
    }

    fn can_join(&self, first: ObjectId, second: ObjectId) -> Result<()> {
        // Text cannot go past a block that is only in the file.
        let between = UnreadPlace::After(Some(first));
        if self.unread().iter().any(|item| item.place == between) {
            return Err(ModelError::InvalidLocation);
        }
        self.can_restructure(first)?;
        self.can_restructure(second)
    }
}

/// Makes one link and one span of a style again of the halves on both sides of a byte.
fn mend(props: &mut ParagraphProperties, at: usize) {
    let links = &mut props.references;
    let is_link = |r: &TextReference| matches!(r.kind, ReferenceKind::Hyperlink(_));
    let left = links.iter().position(|r| is_link(r) && r.bytes.end == at);
    let right = links.iter().position(|r| is_link(r) && r.bytes.start == at);
    if let (Some(left), Some(right)) = (left, right)
        && left != right
        && links[left].kind == links[right].kind
    {
        links[left].bytes.end = links[right].bytes.end;
        links.remove(right);
    }
    let spans = &mut props.characters;
    let left = spans.iter().position(|span| span.bytes.end == at);
    let right = spans.iter().position(|span| span.bytes.start == at);
    if let (Some(left), Some(right)) = (left, right)
        && left != right
        && spans[left].style == spans[right].style
    {
        spans[left].bytes.end = spans[right].bytes.end;
        spans.remove(right);
    }
}

impl Transaction<'_> {
    /// Moves the text of the second paragraph to the end of the first one, with all that belongs to it.
    pub(crate) fn join(&mut self, first: ObjectId, second: ObjectId) -> Result<()> {
        self.model().can_join(first, second)?;
        let at = length(self.model(), first)?;
        let piece = Piece::behind(self.model(), second, 0)?;
        let mut props = self.model().paragraph_properties(first)?.clone();
        let mut formats = self.model().text_formats(first)?.to_vec();
        let (front, rear) = (self.model().entry(first)?, self.model().entry(second)?);
        let runs = crate::divided::rejoined((front, first, at), rear, piece.text.len());
        self.replace_utf8(EditTarget::Object(first), &[(at..at, &piece.text)])?;
        let back = runs.is_some();
        if let Some(runs) = runs {
            self.0.rebind(first, runs)?;
        }
        formats.extend(piece.marks(&mut props, at));
        if back {
            mend(&mut props, at);
        }
        self.0.install_formats(first, formats)?;
        self.set_paragraph_properties(first, props)?;
        self.0.move_comments(second, |bytes| {
            Some((first, bytes.start + at..bytes.end + at))
        })?;
        for (picture, byte) in pictures(self.model(), second)? {
            self.set_picture_anchor(picture, first, byte + at)?;
        }
        self.0.hand_inside(second, first);
        self.0.remove_shell(second).map(drop)
    }

    /// Moves the text of the first paragraph to the start of the second one, which keeps its own format.
    pub(crate) fn join_behind(&mut self, first: ObjectId, second: ObjectId) -> Result<()> {
        self.model().can_join(first, second)?;
        let at = length(self.model(), first)?;
        let front = Piece::behind(self.model(), first, 0)?;
        let rear = Piece::behind(self.model(), second, 0)?;
        let anchored = pictures(self.model(), second)?;
        self.replace_utf8(EditTarget::Object(second), &[(0..0, &front.text)])?;
        let mut props = self.model().paragraph_properties(second)?.clone();
        props.characters.clear();
        props.references.clear();
        props.controls.clear();
        props.breaks.clear();
        let mut formats = front.marks(&mut props, 0);
        formats.extend(rear.marks(&mut props, at));
        self.0.install_formats(second, formats)?;
        self.set_paragraph_properties(second, props)?;
        self.0
            .move_comments(first, |bytes| Some((second, bytes.clone())))?;
        for (picture, byte) in anchored {
            self.set_picture_anchor(picture, second, byte + at)?;
        }
        for (picture, byte) in pictures(self.model(), first)?.into_iter().rev() {
            self.set_picture_anchor(picture, second, byte)?;
            // Pictures stand behind the paragraph that they are anchored in.
            let place = self.model().place(second)?;
            self.move_block(picture, place)?;
        }
        self.0.hand_inside(first, second);
        self.remove(first).map(drop)
    }

    /// Divides the text and all that belongs to it, but no open changes. At the start of a text the
    /// new paragraph comes before it. With `rear` that holds for an empty text as well.
    pub(crate) fn divide_paragraph(
        &mut self,
        id: ObjectId,
        at: usize,
        rear: bool,
    ) -> Result<ObjectId> {
        let model = self.model();
        model.can_restructure(id)?;
        let text = EditTarget::Object(id).text(model)?;
        if !crate::document::text::boundaries(text).any(|stop| stop == at) {
            return Err(ModelError::InvalidLocation);
        }
        let (size, place) = (text.len(), model.place(id)?);
        let mut from = model.paragraph_properties(id)?.clone();
        let (style, format) = (model.object_style(id)?, model.paragraph_format(id)?);
        if at == 0 && (size > 0 || rear) {
            // The text keeps its paragraph, and an empty one comes before it.
            self.insert_paragraph(String::new(), ParagraphPlace::Before(id))?;
            return Ok(id);
        }
        if at == size {
            let new = self.insert_paragraph(String::new(), ParagraphPlace::After(id))?;
            self.mark_front(id, at)?;
            return Ok(new);
        }
        let mut props = ParagraphProperties {
            mark: from.mark.clone(),
            flow: from.flow.clone(),
            ..ParagraphProperties::default()
        };
        if let Some(list) = &mut props.flow.numbering {
            // The list starts again at the front paragraph only.
            list.restart = None;
        }
        let piece = Piece::behind(model, id, at)?;
        let divided = crate::divided::behind(model.entry(id)?, id, at, size);
        let anchored = pictures(model, id)?;
        let kept = anchored.iter().filter(|&&(_, byte)| byte <= at).count();
        let text = Object::Paragraph(piece.text.clone());
        let new = match place {
            Place::Story { story, index } => self.insert_in_story(story, index + 1 + kept, text)?,
            _ => self.insert(text)?,
        };
        self.set_style(new, style)?;
        self.set_paragraph_format(new, format)?;
        let formats = piece.marks(&mut props, 0);
        self.0.install_formats(new, formats)?;
        self.set_paragraph_properties(new, props)?;
        if let Place::Body(index) = place {
            self.move_to(new, index + 1 + kept)?;
        }
        self.0.move_comments(id, |bytes| {
            if bytes.start >= at {
                Some((new, bytes.start - at..bytes.end - at))
            } else {
                // A comment on both parts stays on the first one.
                (bytes.end > at).then_some((id, bytes.start..at))
            }
        })?;
        for &(picture, byte) in &anchored[kept..] {
            self.set_picture_anchor(picture, new, byte - at)?;
        }
        from.mark = self.mark_front(id, at)?;
        self.replace_utf8(EditTarget::Object(id), &[(at..size, "")])?;
        let before = |bytes: &Range<usize>| bytes.start < at || bytes.end <= at;
        from.characters.retain(|s| s.bytes.start < at);
        from.references.retain(|r| before(&r.bytes));
        from.controls.retain(|c| before(&c.bytes));
        from.breaks.retain(|(byte, _)| *byte < at);
        for bytes in (from.characters.iter_mut().map(|s| &mut s.bytes))
            .chain(from.references.iter_mut().map(|r| &mut r.bytes))
        {
            bytes.end = bytes.end.min(at);
        }
        self.set_paragraph_properties(id, from)?;
        if let Some(start) = divided.as_ref().and_then(|d| d.start()) {
            let entry = self.0.objects.get_mut(&id);
            let entry = entry.ok_or(ModelError::MissingObject(id))?;
            let runs = match &mut entry.divided {
                Some(divided) => std::sync::Arc::make_mut(divided).runs_mut(),
                None => &mut entry.runs,
            };
            runs.end_at(Some(start));
        }
        let entry = self.0.objects.get_mut(&new);
        entry.ok_or(ModelError::MissingObject(new))?.divided = divided;
        Ok(new)
    }

    /// The end of the front paragraph gets the format of the text before it, as in Word.
    fn mark_front(&mut self, id: ObjectId, at: usize) -> Result<Format> {
        let mut props = self.model().paragraph_properties(id)?.clone();
        if at > 0 {
            let formats = self.model().text_formats(id)?;
            let run = formats
                .iter()
                .find(|run| run.bytes.start < at && run.bytes.end >= at);
            props.mark = run.map(|run| run.format.clone()).unwrap_or_default();
            self.set_paragraph_properties(id, props.clone())?;
        }
        Ok(props.mark)
    }
}
