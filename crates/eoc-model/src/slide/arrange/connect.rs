use super::*;

/// The numbered point of a shape that one end of a connector is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionSite {
    /// An index into `Model::connection_sites`. An index past its end is kept, and that end floats.
    Site(u32),
    /// A number the file defines for a shape whose sites are not modelled.
    Unplaced(u32),
}

impl Model {
    pub(super) fn attached_point(
        &self,
        target: ObjectId,
        site: Option<ConnectionSite>,
    ) -> Result<Option<[f64; 2]>> {
        let Some(ConnectionSite::Site(index)) = site else {
            return Ok(None);
        };
        Ok(self.connection_sites(target)?.get(index as usize).copied())
    }

    /// The stored sites of a connector, or the site nearest to an end that has none stored.
    pub fn resolved_connection(&self, line: ObjectId) -> Result<[Option<ConnectionSite>; 2]> {
        let Shape::Connector { start, end } = self.slide_drawing(line)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let points = self.connector_points(line)?;
        let mut result = self.slide_object_settings(line)?.connection;
        for ((site, target), [x, y]) in result.iter_mut().zip([start, end]).zip(points) {
            if site.is_none() {
                let distance = |at: &[f64; 2]| (at[0] - x).hypot(at[1] - y);
                *site = self
                    .connection_sites(target)?
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
                    .map(|(index, _)| ConnectionSite::Site(index as u32));
            }
        }
        Ok(result)
    }
}

impl Transaction<'_> {
    pub fn connect_objects(&mut self, start: ObjectId, end: ObjectId) -> Result<ObjectId> {
        let (slide, points) = self.0.connection(None, start, end, [None; 2])?;
        let line = SlideRect::around(&points)?.drawing(Shape::Connector { start, end });
        self.0.arrange(|next| next.insert_on_slide(slide, line))
    }

    /// An end that moves to another shape gives up its stored site.
    pub fn reconnect_objects(
        &mut self,
        line: ObjectId,
        start: ObjectId,
        end: ObjectId,
    ) -> Result<()> {
        let Shape::Connector {
            start: first,
            end: last,
        } = self.0.slide_drawing(line)?.shape
        else {
            return Err(ModelError::InvalidLocation);
        };
        let mut sites = self.0.slide_object_settings(line)?.connection;
        for (site, moved) in sites.iter_mut().zip([first != start, last != end]) {
            *site = site.filter(|_| !moved);
        }
        self.attach(line, [start, end], sites)
    }

    /// Attaches both ends to sites of `Model::connection_sites`. None lets an end float.
    pub fn attach_connector(&mut self, line: ObjectId, sites: [Option<u32>; 2]) -> Result<()> {
        let Shape::Connector { start, end } = self.0.slide_drawing(line)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        for (site, target) in sites.into_iter().zip([start, end]) {
            if let Some(index) = site
                && index as usize >= self.0.connection_sites(target)?.len()
            {
                return Err(ModelError::InvalidLocation);
            }
        }
        let sites = sites.map(|site| site.map(ConnectionSite::Site));
        self.attach(line, [start, end], sites)
    }

    fn attach(
        &mut self,
        line: ObjectId,
        [start, end]: [ObjectId; 2],
        sites: [Option<ConnectionSite>; 2],
    ) -> Result<()> {
        self.0.check_slide_movement(line)?;
        let (_, points) = self.0.connection(Some(line), start, end, sites)?;
        let drawing = SlideRect::around(&points)?.drawing(Shape::Connector { start, end });
        self.0.arrange(|next| {
            next.replace(line, Object::Drawing(drawing))?;
            let mut settings = next.slide_object_settings(line)?.clone();
            settings.connection = sites;
            next.set_slide_object_settings(line, settings)
        })
    }
}
