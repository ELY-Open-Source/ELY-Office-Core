use super::*;
use geometry::{emu, turn};

fn union(rects: &[(ObjectId, SlideRect)]) -> Result<SlideRect> {
    rects
        .iter()
        .map(|&(_, r)| r)
        .reduce(SlideRect::union)
        .ok_or(ModelError::InvalidLocation)
}

fn sites(rect: SlideRect, axis: SlideAxis) -> [i64; 3] {
    let [start, end] = rect.edges(axis);
    [start, start + (end - start) / 2, end]
}

fn shift(axis: SlideAxis, delta: i64) -> [i64; 2] {
    match axis {
        SlideAxis::Horizontal => [delta, 0],
        SlideAxis::Vertical => [0, delta],
    }
}

impl Model {
    fn rectangles(
        &self,
        selected: &SlideSelection,
        minimum: usize,
    ) -> Result<Vec<(ObjectId, SlideRect)>> {
        selected.roots(self, minimum)?;
        selected
            .ids
            .iter()
            .map(|&id| {
                if matches!(self.slide_drawing(id)?.shape, Shape::Connector { .. }) {
                    return Err(ModelError::InvalidLocation);
                }
                self.check_locks(id, true, false)?;
                Ok((id, self.slide_geometry(id)?.bounds))
            })
            .collect()
    }

    fn translate(&mut self, id: ObjectId, delta: [i64; 2]) -> Result<()> {
        let mut drawing = self.slide_drawing(id)?.clone();
        drawing.left_emu = drawing
            .left_emu
            .checked_add(delta[0])
            .ok_or(ModelError::InvalidLocation)?;
        drawing.top_emu = drawing
            .top_emu
            .checked_add(delta[1])
            .ok_or(ModelError::InvalidLocation)?;
        self.replace(id, Object::Drawing(drawing))
    }

    fn change_geometry(
        &mut self,
        selected: &SlideSelection,
        edit: impl FnOnce(&mut Model) -> Result<()>,
    ) -> Result<()> {
        self.arrange(|next| {
            edit(next)?;
            let mut work = selected.ids.clone();
            let mut lines = BTreeSet::new();
            while let Some(id) = work.pop() {
                next.slide_geometry(id)?;
                if let Shape::Group(members) = &next.slide_drawing(id)?.shape {
                    work.extend(members);
                }
                for source in next.dependents(id)? {
                    if matches!(
                        next.object(source)?,
                        Object::Drawing(Drawing {
                            shape: Shape::Connector { .. },
                            ..
                        })
                    ) {
                        lines.insert(source);
                    }
                }
            }
            for line in lines {
                next.connector_points(line)?;
            }
            Ok(())
        })
    }

    fn snap_delta(
        &self,
        selected: &SlideSelection,
        mut delta: [i64; 2],
        snap: SlideSnap,
    ) -> Result<[i64; 2]> {
        let rect = union(&self.rectangles(selected, 1)?)?;
        if !(0..=LIMIT).contains(&snap.tolerance_emu)
            || snap.grid_emu.is_some_and(|g| !(1..=LIMIT).contains(&g))
            || delta.iter().any(|d| !(-2 * LIMIT..=2 * LIMIT).contains(d))
        {
            return Err(ModelError::InvalidLocation);
        }
        let mut targets = Vec::new();
        if snap.objects {
            let excluded: BTreeSet<_> = selected.ids.iter().copied().collect();
            for id in self.root_ids(selected.slide)? {
                if excluded.contains(&id) || !matches!(self.object(id)?, Object::Drawing(_)) {
                    continue;
                }
                let geometry = self.slide_geometry(id)?;
                if geometry.visible_bounds.is_some() {
                    targets.push(geometry.bounds);
                }
            }
        }
        for (i, axis) in [SlideAxis::Horizontal, SlideAxis::Vertical]
            .into_iter()
            .enumerate()
        {
            let points = sites(rect, axis).map(|v| v + delta[i]);
            let mut best: Option<i64> = None;
            let mut consider = |offset: i64| {
                if offset.abs() <= snap.tolerance_emu && best.is_none_or(|v| offset.abs() < v.abs())
                {
                    best = Some(offset);
                }
            };
            if snap.guides {
                for &guide in self.slide_guides(selected.slide)? {
                    if let (SlideAxis::Horizontal, SlideGuide::Vertical(at))
                    | (SlideAxis::Vertical, SlideGuide::Horizontal(at)) = (axis, guide)
                    {
                        for point in points {
                            consider(at - point);
                        }
                    }
                }
            }
            for &other in &targets {
                for site in sites(other, axis) {
                    for point in points {
                        consider(site - point);
                    }
                }
            }
            if let Some(grid) = snap.grid_emu {
                let rest = points[0].rem_euclid(grid);
                consider(-rest);
                consider(grid - rest);
            }
            delta[i] += best.unwrap_or(0);
        }
        Ok(delta)
    }
}

impl Transaction<'_> {
    pub fn move_objects(&mut self, selected: &SlideSelection, delta_emu: [i64; 2]) -> Result<()> {
        self.snap_objects(selected, delta_emu, SlideSnap::default())
            .map(drop)
    }

    pub fn snap_objects(
        &mut self,
        selected: &SlideSelection,
        delta_emu: [i64; 2],
        snap: SlideSnap,
    ) -> Result<[i64; 2]> {
        let delta = self.0.snap_delta(selected, delta_emu, snap)?;
        self.0.change_geometry(selected, |next| {
            for &id in &selected.ids {
                next.translate(id, delta)?;
            }
            Ok(())
        })?;
        Ok(delta)
    }

    pub fn align_objects(
        &mut self,
        selected: &SlideSelection,
        alignment: SlideAlign,
        to: AlignTo,
    ) -> Result<()> {
        let rects = self
            .0
            .rectangles(selected, if to == AlignTo::Slide { 1 } else { 2 })?;
        let reference = match to {
            AlignTo::First => rects[0].1,
            AlignTo::Selection => union(&rects)?,
            AlignTo::Slide => {
                let size = self.0.slide_size().ok_or(ModelError::InvalidLocation)?;
                let page = SlideRect {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: size.width_emu,
                    height_emu: size.height_emu,
                };
                page.validate()?;
                page
            }
        };
        let (axis, index) = match alignment {
            SlideAlign::Left => (SlideAxis::Horizontal, 0),
            SlideAlign::Center => (SlideAxis::Horizontal, 1),
            SlideAlign::Right => (SlideAxis::Horizontal, 2),
            SlideAlign::Top => (SlideAxis::Vertical, 0),
            SlideAlign::Middle => (SlideAxis::Vertical, 1),
            SlideAlign::Bottom => (SlideAxis::Vertical, 2),
        };
        let target = sites(reference, axis)[index];
        self.0.change_geometry(selected, |next| {
            for (id, rect) in rects {
                next.translate(id, shift(axis, target - sites(rect, axis)[index]))?;
            }
            Ok(())
        })
    }

    pub fn match_object_size(&mut self, selected: &SlideSelection, size: MatchSize) -> Result<()> {
        selected.roots(self.0, 2)?;
        let first = SlideRect::from(self.0.slide_drawing(selected.ids[0])?);
        first.validate()?;
        self.0.change_geometry(selected, |next| {
            for &id in &selected.ids {
                let mut drawing = next.slide_drawing(id)?.clone();
                if matches!(drawing.shape, Shape::Connector { .. }) {
                    return Err(ModelError::InvalidLocation);
                }
                next.check_locks(id, false, true)?;
                let old = SlideRect::from(&drawing);
                if size != MatchSize::Height {
                    drawing.width_emu = first.width_emu;
                }
                if size != MatchSize::Width {
                    drawing.height_emu = first.height_emu;
                }
                let mut style = next.drawing_style(id)?.cloned().unwrap_or_default();
                geometry::scale_local(&mut drawing, &mut style, old, false)?;
                next.replace(id, Object::Drawing(drawing))?;
                next.set_drawing_style(id, style)?;
            }
            Ok(())
        })
    }

    pub fn distribute_objects(&mut self, selected: &SlideSelection, axis: SlideAxis) -> Result<()> {
        let mut rects = self.0.rectangles(selected, 3)?;
        rects.sort_by_key(|(_, rect)| rect.edges(axis));
        let last = rects.len() - 1;
        let left = i128::from(rects[0].1.edges(axis)[0]);
        let right = i128::from(rects[last].1.edges(axis)[1]);
        let span = |rect: SlideRect| {
            let [from, to] = rect.edges(axis);
            i128::from(to - from)
        };
        let gaps = right - left - rects.iter().map(|&(_, r)| span(r)).sum::<i128>();
        self.0.change_geometry(selected, |next| {
            let mut occupied = left;
            for (i, &(id, rect)) in rects[..last].iter().enumerate() {
                // Divide the cumulative gap to avoid accumulating integer rounding across objects.
                let target = occupied + (gaps * i as i128).div_euclid(last as i128);
                let distance = target - i128::from(rect.edges(axis)[0]);
                next.translate(
                    id,
                    shift(
                        axis,
                        i64::try_from(distance).map_err(|_| ModelError::InvalidLocation)?,
                    ),
                )?;
                occupied += span(rect);
            }
            Ok(())
        })
    }

    /// Clockwise angle in 1/60000 of a degree. The default pivot is the selection's center.
    pub fn rotate_objects(
        &mut self,
        selected: &SlideSelection,
        angle: i32,
        center_emu: Option<[i64; 2]>,
    ) -> Result<()> {
        let rects = self.0.rectangles(selected, 1)?;
        let center = match center_emu {
            Some(point) if point.iter().all(|n| (-LIMIT..=LIMIT).contains(n)) => {
                point.map(|n| n as f64)
            }
            Some(_) => return Err(ModelError::InvalidLocation),
            None if rects.len() == 1 => SlideRect::from(self.0.slide_drawing(rects[0].0)?).center(),
            None => union(&rects)?.center(),
        };
        let (sin, cos) = turn(angle);
        self.0.change_geometry(selected, |next| {
            for (id, _) in rects {
                next.check_slide_movement(id)?;
                let mut style = next.drawing_style(id)?.cloned().unwrap_or_default();
                let mut drawing = next.slide_drawing(id)?.clone();
                let [cx, cy] = SlideRect::from(&drawing).center();
                let (x, y) = (cx - center[0], cy - center[1]);
                drawing.left_emu =
                    emu(center[0] + x * cos - y * sin - drawing.width_emu as f64 * 0.5)?;
                drawing.top_emu =
                    emu(center[1] + x * sin + y * cos - drawing.height_emu as f64 * 0.5)?;
                style.angle =
                    (i64::from(style.angle) + i64::from(angle)).rem_euclid(360 * 60_000) as i32;
                next.replace(id, Object::Drawing(drawing))?;
                next.set_drawing_style(id, style)?;
            }
            Ok(())
        })
    }

    pub fn crop_objects(&mut self, selected: &SlideSelection, crop: Crop) -> Result<()> {
        selected.check(self.0, 1)?;
        self.0.arrange(|next| {
            for &id in &selected.ids {
                next.check_locks(id, false, true)?;
                let mut drawing = next.slide_drawing(id)?.clone();
                let Shape::Picture(picture) = &mut drawing.shape else {
                    return Err(ModelError::InvalidLocation);
                };
                picture.crop = crop;
                next.replace(id, Object::Drawing(drawing))?;
            }
            Ok(())
        })
    }

    pub fn connect_objects(&mut self, start: ObjectId, end: ObjectId) -> Result<ObjectId> {
        let (slide, points) = self.0.connection(None, start, end)?;
        let line = SlideRect::around(&points)?.drawing(Shape::Connector { start, end });
        self.0.arrange(|next| next.insert_on_slide(slide, line))
    }

    pub fn reconnect_objects(
        &mut self,
        line: ObjectId,
        start: ObjectId,
        end: ObjectId,
    ) -> Result<()> {
        if !matches!(self.0.slide_drawing(line)?.shape, Shape::Connector { .. }) {
            return Err(ModelError::InvalidLocation);
        }
        self.0.check_slide_movement(line)?;
        let (_, points) = self.0.connection(Some(line), start, end)?;
        let drawing = SlideRect::around(&points)?.drawing(Shape::Connector { start, end });
        self.0
            .arrange(|next| next.replace(line, Object::Drawing(drawing)))
    }
}
