use super::*;

#[derive(Default)]
struct Index(BTreeMap<SlideId, Vec<CommentId>>);

impl Index {
    fn new(model: &Model) -> Result<Self> {
        let mut index = Self::default();
        for (id, comment) in model.comments() {
            let CommentTarget::Slide { slide, .. } = comment.target else {
                return Err(Error::Unrepresentable);
            };
            index.0.entry(slide).or_default().push(id);
        }
        Ok(index)
    }

    fn ids(&self, page: SlideId) -> &[CommentId] {
        self.0.get(&page).map_or(&[], Vec::as_slice)
    }
}

struct Changes<'m> {
    before: &'m Model,
    after: &'m Model,
    old: Index,
    new: Index,
    pages: BTreeSet<SlideId>,
}

fn origin(before: &Model, after: &Model, page: SlideId) -> Option<SlideId> {
    if before.slide_settings(page).is_ok() {
        return Some(page);
    }
    after
        .slide_source(page)
        .filter(|&source| before.slide_settings(source).is_ok())
}

fn references(root: Node<'_, '_>, keys: &BTreeSet<&str>) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let targets = odf::slides::anchors::References::read(root)?;
    check(!keys.iter().any(|key| targets.referenced(key)))?;
    odf::verify::verify_targets(root, keys, true)?;
    for node in root.descendants().filter(Node::is_element) {
        if let Some(parent) = node.attribute((LOEXT, "parent-name")) {
            check(!keys.contains(parent))?;
        }
    }
    Ok(())
}

fn names<'a>(root: Node<'a, '_>) -> BTreeSet<&'a str> {
    root.descendants()
        .filter(|n| n.has_tag_name((OFFICE, "annotation")))
        .filter_map(|n| n.attribute((OFFICE, "name")))
        .collect()
}

impl<'m> Changes<'m> {
    fn new(before: &'m Model, after: &'m Model) -> Result<Self> {
        let old = Index::new(before)?;
        let new = Index::new(after)?;
        let mut pages = BTreeSet::new();
        for &page in after.slides() {
            let source = origin(before, after, page);
            let prior = source.map_or(&[][..], |id| old.ids(id));
            let current = new.ids(page);
            let notes = source
                .map(|id| before.slide_notes(id))
                .transpose()?
                .unwrap_or_default();
            if notes != after.slide_notes(page)?
                || prior != current
                || (source != Some(page) && !notes.is_empty())
            {
                pages.insert(page);
            } else {
                for &id in current {
                    if before.comment(id)? != after.comment(id)?
                        || before.comment_thread(id)? != after.comment_thread(id)?
                    {
                        pages.insert(page);
                        break;
                    }
                }
            }
        }
        Ok(Self {
            before,
            after,
            old,
            new,
            pages,
        })
    }

    fn patch(&self, parts: &Parts) -> Result<String> {
        let source = parts.text(CONTENT)?;
        let doc = parse(source)?;
        let root = doc.root_element();
        let version = odf::version(root, parts)?;
        let body = odf::body(root, DocumentApp::Show)?;
        let mut edits = Edits::default();
        let mut names = Names::default();
        names.reserve(root);
        let mut removed = BTreeSet::new();
        let mut remaining = MAX_EXPANDED_BYTES;
        let mut nodes = units(body, DocumentApp::Show);
        for &slide in self.after.slides() {
            let page = nodes.next().ok_or(Error::InvalidSlideIndex)?;
            if !self.pages.contains(&slide) {
                continue;
            }
            let initial = origin(self.before, self.after, slide);
            let prior = initial
                .map(|id| self.before.slide_notes(id))
                .transpose()?
                .unwrap_or_default();
            let mut tail = String::new();
            notes::update(
                page,
                prior,
                self.after.slide_notes(slide)?,
                &mut edits,
                &mut tail,
            )?;
            let old = initial.map_or(&[][..], |id| self.old.ids(id));
            let new = self.new.ids(slide);
            if !old.is_empty() || !new.is_empty() {
                let scan = annotations::scan(page, slide, version, &mut remaining)?;
                check(scan.threads.len() == old.len())?;
                let mut entries = BTreeMap::new();
                for (&id, item) in old.iter().zip(scan.threads) {
                    let mut original = self.before.comment(id)?.clone();
                    let CommentTarget::Slide { slide: target, .. } = &mut original.target else {
                        return Err(Error::Unrepresentable);
                    };
                    *target = slide;
                    check(
                        original == item.root && self.before.comment_thread(id)? == &item.thread,
                    )?;
                    entries.insert(id, item);
                }
                let mut output = annotations::Writer {
                    version,
                    names: &mut names,
                    tail: &mut tail,
                    edits: &mut edits,
                };
                for &id in new {
                    let key = if initial == Some(slide) {
                        id
                    } else {
                        self.after.comment_source(id)?.unwrap_or(id)
                    };
                    let existing = entries.remove(&key);
                    if self.before.comment(key).is_ok() {
                        check(existing.is_some())?;
                    }
                    output.update(
                        existing.as_ref(),
                        self.after.comment(id)?,
                        self.after.comment_thread(id)?,
                    )?;
                }
                for entry in entries.into_values() {
                    for node in entry.marks {
                        for item in node.descendants().filter(Node::is_element) {
                            for key in [
                                (OFFICE, "name"),
                                (annotations::XML, "id"),
                                (DRAW, "id"),
                                (DRAW, "name"),
                            ] {
                                if let Some(value) = item.attribute(key) {
                                    removed.insert(value);
                                }
                            }
                        }
                        edits.replace(node.range(), String::new());
                    }
                }
            }
            if !tail.is_empty() {
                edits.append(page, tail)?;
            }
        }
        check(nodes.next().is_none())?;
        let output = odf::preserve_extension(root, edits.apply(source)?)?;
        self.verify(parts, root, &output, version, &removed)?;
        Ok(output)
    }

    fn verify(
        &self,
        parts: &Parts,
        original: Node<'_, '_>,
        source: &str,
        version: OdfVersion,
        removed: &BTreeSet<&str>,
    ) -> Result<()> {
        let doc = parse(source)?;
        let root = doc.root_element();
        check(odf::version(root, parts)? == version)?;
        let body = odf::body(root, DocumentApp::Show)?;
        let added = names(root)
            .difference(&names(original))
            .copied()
            .collect::<BTreeSet<_>>();
        references(original, &added)?;
        references(root, removed)?;
        let changed = added.union(removed).copied().collect::<BTreeSet<_>>();
        if !changed.is_empty() {
            for key in parts.names().filter(|&key| {
                !matches!(key, CONTENT | odf::INDEX)
                    && (key.ends_with(".xml") || key.ends_with(".rdf"))
            }) {
                let xml = parts.text(key)?;
                let local = key == odf::STYLES;
                if (local && xml.contains('#'))
                    || xml.contains("content.xml#")
                    || xml.contains("&#")
                {
                    odf::verify::verify_targets(parse(xml)?.root_element(), &changed, local)?;
                }
            }
        }
        let mut remaining = MAX_EXPANDED_BYTES;
        let mut pages = units(body, DocumentApp::Show);
        for &slide in self.after.slides() {
            let node = pages.next().ok_or(Error::InvalidSlideIndex)?;
            if !self.pages.contains(&slide) {
                continue;
            }
            let notes = self.after.slide_notes(slide)?;
            match notes::parse(node, &mut remaining) {
                Ok(item) => check(item.value == notes)?,
                Err(Error::Unsupported) if notes.is_empty() => {}
                Err(e) => return Err(e),
            }
            let scan = annotations::scan(node, slide, version, &mut remaining)?;
            let current = self.new.ids(slide);
            check(scan.threads.len() == current.len())?;
            for (item, &id) in scan.threads.iter().zip(current) {
                check(
                    &item.root == self.after.comment(id)?
                        && &item.thread == self.after.comment_thread(id)?,
                )?;
            }
        }
        Ok(())
    }
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let changes = Changes::new(before, after)?;
    if changes.pages.is_empty() {
        return Ok(());
    }
    let xml = changes.patch(out)?;
    if xml != out.text(CONTENT)? {
        out.set(CONTENT, xml)?;
    }
    Ok(())
}
