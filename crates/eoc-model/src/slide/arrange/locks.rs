use super::*;

impl Model {
    pub(crate) fn check_slide_relations(
        &self,
        id: Option<ObjectId>,
        shape: &Shape,
        slide: Option<SlideId>,
    ) -> Result<()> {
        let (Some(_), Shape::Group(children)) = (slide, shape) else {
            return Ok(());
        };
        for &child in children {
            if let Some(owner) = self.group_parent(child)?
                && Some(owner) != id
            {
                return Err(ModelError::ObjectInUse {
                    target: child,
                    source: owner,
                });
            }
        }
        let mut depth = 1;
        let mut parent = id;
        while let Some(ancestor) = parent {
            parent = self.group_parent(ancestor)?;
            if parent.is_some() {
                depth += 1;
                if depth >= MAX_DEPTH {
                    return Err(ModelError::ResourceLimit);
                }
            }
        }
        let mut work = vec![(children.as_slice(), depth)];
        while let Some((children, depth)) = work.pop() {
            if depth >= MAX_DEPTH {
                return Err(ModelError::ResourceLimit);
            }
            for &child in children {
                if let Object::Drawing(Drawing {
                    shape: Shape::Group(members),
                    ..
                }) = self.object(child)?
                {
                    work.push((members, depth + 1));
                }
            }
        }
        Ok(())
    }

    pub(in crate::slide) fn check_locks(
        &self,
        id: ObjectId,
        position: bool,
        size: bool,
    ) -> Result<()> {
        if self.slide_of(id)?.is_none() || !(position || size) {
            return Ok(());
        }
        let check = |target| {
            let settings = self.slide_object_settings(target)?;
            if position && settings.lock_position || size && settings.lock_size {
                return Err(ModelError::ReadOnly);
            }
            Ok(())
        };
        let mut parent = self.group_parent(id)?;
        while let Some(owner) = parent {
            check(owner)?;
            parent = self.group_parent(owner)?;
        }
        let mut work = vec![id];
        while let Some(child) = work.pop() {
            check(child)?;
            if let Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) = self.object(child)?
            {
                work.extend(members);
            }
        }
        Ok(())
    }

    pub(crate) fn check_slide_movement(&self, id: ObjectId) -> Result<()> {
        self.check_locks(id, true, true)
    }

    pub(crate) fn check_slide_rotation(&self, id: ObjectId, style: &DrawingStyle) -> Result<()> {
        if self.slide_of(id)?.is_some() {
            let old = self.drawing_style(id)?.cloned().unwrap_or_default();
            if (old.angle, old.flip_x, old.flip_y) != (style.angle, style.flip_x, style.flip_y) {
                self.check_slide_movement(id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn check_slide_replacement(&self, id: ObjectId, object: &Object) -> Result<()> {
        if self.slide_of(id)?.is_none() {
            return Ok(());
        }
        let old = self.object(id)?;
        let (Object::Drawing(a), Object::Drawing(b)) = (old, object) else {
            if std::mem::discriminant(old) != std::mem::discriminant(object) {
                self.check_slide_movement(id)?;
            }
            return Ok(());
        };
        let position = (a.left_emu, a.top_emu) != (b.left_emu, b.top_emu);
        let size = (a.width_emu, a.height_emu) != (b.width_emu, b.height_emu);
        if position || size {
            SlideRect::from(b).validate()?;
        }
        if std::mem::discriminant(&a.shape) != std::mem::discriminant(&b.shape)
            || matches!(a.shape, Shape::Group(_) | Shape::Connector { .. }) && a.shape != b.shape
        {
            return self.check_slide_movement(id);
        }
        let crop = matches!((&a.shape, &b.shape), (Shape::Picture(first), Shape::Picture(second)) if first.crop != second.crop);
        self.check_locks(id, position, size || crop)
    }
}
