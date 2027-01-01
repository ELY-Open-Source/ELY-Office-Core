use super::*;

fn reorder(ids: &mut [ObjectId], selected: &BTreeSet<ObjectId>, order: LayerOrder) {
    match order {
        LayerOrder::Front => ids.sort_by_key(|id| selected.contains(id)),
        LayerOrder::Back => ids.sort_by_key(|id| !selected.contains(id)),
        LayerOrder::Forward => {
            for i in (1..ids.len()).rev() {
                if selected.contains(&ids[i - 1]) && !selected.contains(&ids[i]) {
                    ids.swap(i - 1, i);
                }
            }
        }
        LayerOrder::Backward => {
            for i in 1..ids.len() {
                if !selected.contains(&ids[i - 1]) && selected.contains(&ids[i]) {
                    ids.swap(i - 1, i);
                }
            }
        }
    }
}

impl Model {
    /// In back-to-front order, each group immediately followed by its ordered members.
    pub fn slide_layers(&self, slide: SlideId) -> Result<Vec<SlideObjectLayer>> {
        let ids = self
            .page_objects()?
            .remove(&slide)
            .ok_or(ModelError::MissingSlide(slide))?;
        self.ordered_layers(slide, &ids)
    }

    pub fn slide_layers_by_page(&self) -> Result<BTreeMap<SlideId, Vec<SlideObjectLayer>>> {
        self.page_objects()?
            .into_iter()
            .map(|(slide, ids)| Ok((slide, self.ordered_layers(slide, &ids)?)))
            .collect()
    }

    fn ordered_layers(&self, slide: SlideId, ids: &[ObjectId]) -> Result<Vec<SlideObjectLayer>> {
        let mut children = BTreeSet::new();
        for &id in ids {
            if let Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) = self.object(id)?
            {
                for &child in members {
                    if !children.insert(child) || self.slide_of(child)? != Some(slide) {
                        return Err(ModelError::InvalidLocation);
                    }
                }
            }
        }
        let mut work = ids
            .iter()
            .rev()
            .filter(|id| !children.contains(*id))
            .map(|&id| SlideObjectLayer {
                id,
                parent: None,
                depth: 0,
            })
            .collect::<Vec<_>>();
        let mut layers = Vec::with_capacity(ids.len());
        while let Some(layer) = work.pop() {
            if layer.depth >= MAX_DEPTH {
                return Err(ModelError::ResourceLimit);
            }
            layers.push(layer);
            if let Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) = self.object(layer.id)?
            {
                work.extend(members.iter().rev().map(|&id| SlideObjectLayer {
                    id,
                    parent: Some(layer.id),
                    depth: layer.depth + 1,
                }));
            }
        }
        if layers.len() != ids.len() {
            return Err(ModelError::InvalidLocation);
        }
        Ok(layers)
    }

    pub(super) fn root_ids(&self, slide: SlideId) -> Result<Vec<ObjectId>> {
        Ok(self
            .slide_layers(slide)?
            .into_iter()
            .filter(|layer| layer.parent.is_none())
            .map(|layer| layer.id)
            .collect())
    }

    fn place_roots(&mut self, slide: SlideId, order: &[ObjectId]) -> Result<()> {
        let roots: BTreeSet<_> = self.root_ids(slide)?.into_iter().collect();
        if roots.len() != order.len() || roots != order.iter().copied().collect() {
            return Err(ModelError::InvalidLocation);
        }
        let mut replacements = order.iter().copied();
        *self.edit_order() = self
            .order
            .iter()
            .map(|old| {
                if roots.contains(old) {
                    replacements.next().ok_or(ModelError::InvalidLocation)
                } else {
                    Ok(*old)
                }
            })
            .collect::<Result<_>>()?;
        Ok(())
    }

    pub(crate) fn duplicate_slide_group(&mut self, id: ObjectId) -> Result<ObjectId> {
        let slide = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let layers = self.slide_layers(slide)?;
        let start = layers
            .iter()
            .position(|layer| layer.id == id)
            .ok_or(ModelError::MissingObject(id))?;
        let depth = layers[start].depth;
        let mut copies = BTreeMap::new();
        for layer in layers[start..]
            .iter()
            .take_while(|layer| layer.id == id || layer.depth > depth)
        {
            self.check_copy(layer.id)?;
            copies.insert(layer.id, ObjectId(crate::allocate(&crate::NEXT_ID)?));
        }
        self.arrange(|next| {
            let at = next
                .order()
                .iter()
                .rposition(|key| next.objects[key].slide == Some(slide))
                .ok_or(ModelError::MissingSlide(slide))?
                + 1;
            let mut lines = Vec::new();
            for (offset, layer) in layers[start..start + copies.len()].iter().enumerate() {
                let source = layer.id;
                let copy = copies[&source];
                let mut entry = next.entry(source)?.clone();
                let mut drawing = next.slide_drawing(source)?.clone();
                remap_slide_shape(&mut drawing.shape, &copies);
                if matches!(drawing.shape, Shape::Connector { .. }) {
                    lines.push(copy);
                }
                entry.object = Arc::new(Object::Drawing(drawing));
                entry.source = Some(entry.source.unwrap_or(source));
                next.incoming
                    .extend(entry.object.relations().map(|edge| (edge.target(), copy)));
                next.objects.insert(copy, entry);
                next.edit_order().insert(at + offset, copy);
                next.copy_diagnostics(source, copy);
            }
            for line in lines {
                next.connector_points(line)?;
            }
            for &copy in copies.values() {
                next.place_media_call(copy)?;
            }
            Ok(copies[&id])
        })
    }

    // Every reference to the groups must be gone, see `release_groups`.
    pub(in crate::slide) fn dissolve_groups(
        &mut self,
        selected: &SlideSelection,
    ) -> Result<Vec<ObjectId>> {
        selected.roots(self, 1)?;
        let ids: BTreeSet<_> = selected.ids.iter().copied().collect();
        self.arrange(|next| {
            let mut order = Vec::new();
            let mut released = Vec::new();
            for id in next.root_ids(selected.slide)? {
                if !ids.contains(&id) {
                    order.push(id);
                    continue;
                }
                next.check_slide_movement(id)?;
                if next.drawing_style(id)?.is_some_and(|s| !s.transform_only())
                    || next.entry(id)?.slide_link.is_some()
                    || next.entry(id)?.show_action.is_some()
                {
                    return Err(ModelError::InvalidLocation);
                }
                let hidden = next.slide_object_settings(id)?.hidden;
                let space = next.group_space(id)?;
                let Shape::Group(members) = &next.slide_drawing(id)?.shape else {
                    return Err(ModelError::InvalidLocation);
                };
                let detached = members
                    .iter()
                    .map(|&child| Ok((child, next.detached(id, space, child)?)))
                    .collect::<Result<Vec<_>>>()?;
                next.remove(id)?;
                for (child, (drawing, style)) in detached {
                    next.replace(child, Object::Drawing(drawing))?;
                    next.set_drawing_style(child, style)?;
                    if hidden {
                        let mut settings = next.slide_object_settings(child)?.clone();
                        settings.hidden = true;
                        next.set_slide_object_settings(child, settings)?;
                    }
                    order.push(child);
                    released.push(child);
                }
            }
            next.place_roots(selected.slide, &order)?;
            Ok(released)
        })
    }
}

impl Transaction<'_> {
    pub fn order_objects(&mut self, selected: &SlideSelection, order: LayerOrder) -> Result<()> {
        let owner = selected.check(self.0, 1)?;
        let ids = selected.ids.iter().copied().collect();
        for &id in &selected.ids {
            self.0.check_slide_movement(id)?;
        }
        self.0.arrange(|next| {
            if let Some(parent) = owner {
                let mut group = next.slide_drawing(parent)?.clone();
                let Shape::Group(members) = &mut group.shape else {
                    return Err(ModelError::InvalidLocation);
                };
                reorder(members, &ids, order);
                next.replace(parent, Object::Drawing(group))
            } else {
                let mut roots = next.root_ids(selected.slide)?;
                reorder(&mut roots, &ids, order);
                next.place_roots(selected.slide, &roots)
            }
        })
    }

    pub fn group_objects(&mut self, selected: &SlideSelection) -> Result<ObjectId> {
        selected.roots(self.0, 2)?;
        let ids: BTreeSet<_> = selected.ids.iter().copied().collect();
        let roots = self.0.root_ids(selected.slide)?;
        let members: Vec<_> = roots
            .iter()
            .copied()
            .filter(|id| ids.contains(id))
            .collect();
        let last = *members.last().ok_or(ModelError::InvalidLocation)?;
        let mut bounds: Option<SlideRect> = None;
        for &id in &members {
            self.0.check_slide_movement(id)?;
            let rect = self.0.slide_geometry(id)?.bounds;
            bounds = Some(bounds.map_or(rect, |previous| previous.union(rect)));
        }
        let bounds = bounds.ok_or(ModelError::InvalidLocation)?;
        self.0.arrange(|next| {
            let group =
                next.insert_on_slide(selected.slide, bounds.drawing(Shape::Group(members)))?;
            next.set_slide_object_settings(
                group,
                SlideObjectSettings {
                    child_space: Some(bounds),
                    ..Default::default()
                },
            )?;
            let order = roots
                .into_iter()
                .filter_map(|id| {
                    if id == last {
                        Some(group)
                    } else {
                        (!ids.contains(&id)).then_some(id)
                    }
                })
                .collect::<Vec<_>>();
            next.place_roots(selected.slide, &order)?;
            Ok(group)
        })
    }
}
