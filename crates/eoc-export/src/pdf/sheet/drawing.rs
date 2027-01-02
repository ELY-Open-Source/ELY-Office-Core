//! Charts and shapes stay vectors with real text, and bitmaps keep their own pixels.
use super::*;
use crate::pdf::shaped::Shaped;
use crate::pdf::vector::path;
use crate::sheet::PlacedDrawing;
use eoc_model::{DrawingStyle, ObjectId, Picture, Stroke, VectorPath};
use eoc_render::{GlyphCanvas, ImageFormat, Medium, Rect, RenderError};
use eoc_table::drawings::Piece;

/// Pixels per EMU for pictures that have no pixels of their own.
const DENSITY: f64 = 300. / 914_400.;

impl<'a, 'f> Painter<'a, 'f> {
    fn brush(&mut self) -> Brush<'_, 'a, 'f> {
        Brush {
            out: &mut self.out,
            tags: &mut self.tags,
            subsets: &mut self.subsets,
            paints: &mut self.paints,
            base: self.base.as_ref(),
        }
    }
}

impl Painter<'_, '_> {
    pub(super) fn drawing(
        &mut self,
        page: &mut Page,
        source: &PlacedPage,
        item: &PlacedDrawing,
        index: usize,
        area: &mut Area,
    ) -> Result<()> {
        let Some((visible, pieces)) = item.pieces(source.source.percent) else {
            return Ok(());
        };
        let bounds = [
            visible.left,
            visible.top,
            visible.right - visible.left,
            visible.bottom - visible.top,
        ]
        .map(|v| v.round() as i64);
        let key = (
            item.cells.first_row,
            item.cells.first_column,
            item.name.clone(),
        );
        let figure = if area.figures.insert(key) {
            let node = self.tags.tree.add(area.section, Role::Figure, (index, 0))?;
            let alt = [&item.alt_text, &item.name]
                .into_iter()
                .find(|text| !text.is_empty());
            self.tags.tree.get_mut(node).alt = alt.cloned();
            self.tags.bounds(node, page.height, bounds);
            Some(node)
        } else {
            None
        };
        let [x, y, w, h] = bounds.map(pt);
        writeln!(page.content, "q\n{x} {y} {w} {h} re W n")?;
        for (index, piece) in pieces.into_iter().enumerate() {
            self.out.check()?;
            let owner = (figure, (index, 0));
            match piece {
                Piece::Chart {
                    layout,
                    size,
                    frame,
                } => {
                    let [w, h] = size;
                    writeln!(
                        page.content,
                        "q {} 0 0 {} {} {} cm\n0 0 {w} {h} re W n",
                        points((frame.right - frame.left) / f64::from(w)),
                        points((frame.bottom - frame.top) / f64::from(h)),
                        points(frame.left),
                        points(frame.top)
                    )?;
                    self.brush().chart(page, layout, size, figure)?;
                    page.content.push_str("Q\n");
                }
                Piece::Picture {
                    picture,
                    frame,
                    angle,
                    flips: [flip_x, flip_y],
                } => {
                    let style = DrawingStyle {
                        angle,
                        flip_x,
                        flip_y,
                        ..DrawingStyle::default()
                    };
                    let object = item.cells.table;
                    let format = ImageFormat::detect(picture.data.bytes())
                        .map_err(|source| PdfError::Image { object, source })?;
                    if format == ImageFormat::Svg {
                        self.rendered(page, object, (picture, &frame, &style), &visible, owner)?;
                    } else {
                        self.picture(page, source, object, (picture, &frame, &style), owner)?;
                    }
                }
                Piece::Path {
                    path,
                    fill,
                    stroke,
                    origin,
                } => {
                    let scale = real(f64::from(source.source.percent) / 100.);
                    self.brush().open(page, owner.0, owner.1)?;
                    let [x, y] = origin.map(points);
                    writeln!(page.content, "q {scale} 0 0 {scale} {x} {y} cm")?;
                    self.outline(page, &path, fill, stroke)?;
                    page.content.push_str("Q\nEMC\n");
                }
                Piece::Text {
                    text,
                    line,
                    origin,
                    zoom,
                    rgba: [r, g, b, a],
                    clip,
                } => {
                    let shaped = Shaped {
                        text,
                        line,
                        x: 0,
                        baseline: 0,
                        color: [r, g, b],
                        formats: &[],
                        issues: &[],
                        rules: eoc_render::LineRules::SHEET,
                    };
                    if line.clusters.is_empty() {
                        continue;
                    }
                    let Some(value) = shaped.value()? else {
                        continue;
                    };
                    let node = figure
                        .map(|figure| {
                            let key = (index + 1, 0);
                            self.tags.tree.add(figure, Role::Paragraph, key)
                        })
                        .transpose()?;
                    let [x, y, w, h] = [
                        clip.left,
                        clip.top,
                        clip.right - clip.left,
                        clip.bottom - clip.top,
                    ]
                    .map(points);
                    writeln!(page.content, "q {x} {y} {w} {h} re W n")?;
                    let [x, y] = origin.map(points);
                    let [across, down] = zoom.map(real);
                    writeln!(page.content, "{across} 0 0 {down} {x} {y} cm")?;
                    self.paints.opacity(page, a)?;
                    self.brush().open(page, node, (0, 0))?;
                    shaped.paint(
                        &mut self.out,
                        &mut self.subsets,
                        page,
                        value,
                        self.base.as_ref(),
                    )?;
                    page.content.push_str("EMC\nQ\n");
                }
            }
        }
        page.content.push_str("Q\n");
        Ok(())
    }

    fn outline(
        &mut self,
        page: &mut Page,
        shape: &VectorPath,
        fill: Option<[u8; 4]>,
        stroke: Option<Stroke>,
    ) -> Result<()> {
        if let Some([r, g, b, a]) = fill.filter(|rgba| rgba[3] > 0) {
            page.content.push_str("q\n");
            self.paints.opacity(page, a)?;
            page.content.push_str(&color([r, g, b]));
            path(page, shape, &mut self.out)?;
            page.content
                .push_str(if shape.even_odd { "f*\nQ\n" } else { "f\nQ\n" });
        }
        if let Some(stroke) = stroke.filter(|stroke| stroke.rgba[3] > 0) {
            let [r, g, b, a] = stroke.rgba;
            page.content.push_str("q\n");
            self.paints.opacity(page, a)?;
            page.content.push_str(&scene::stroke_color([r, g, b]));
            // The canvas draws round ends and cuts corners at the same limit.
            writeln!(
                page.content,
                "1 J 4 M {} w",
                points(stroke.width_emu as f64)
            )?;
            path(page, shape, &mut self.out)?;
            page.content.push_str("S\nQ\n");
        }
        Ok(())
    }

    fn picture(
        &mut self,
        page: &mut Page,
        source: &PlacedPage,
        object: ObjectId,
        (picture, frame, style): (&Picture, &Rect, &DrawingStyle),
        (figure, key): (Option<Node>, Key),
    ) -> Result<()> {
        let edge = |v: f64| v.round() as i64;
        let (left, top) = (edge(frame.left), edge(frame.top));
        let (right, bottom) = (edge(frame.right), edge(frame.bottom));
        let image = PrintedImage {
            object,
            x: left,
            y: top,
            width: (right - left).max(1),
            height: (bottom - top).max(1),
            behind: false,
            repeated: false,
            bounds: eoc_doc::WrapRect {
                left,
                top,
                right,
                bottom,
            },
        };
        let width =
            i64::try_from(source.width).map_err(|_| PdfError::InvalidPage(source.physical))?;
        let Some(placed) = image::picture(
            &mut self.out,
            picture,
            self.subsets.fonts(),
            source.physical,
            [width, page.height],
            &image,
            style,
        )?
        else {
            return Ok(());
        };
        page.picture(placed.id);
        self.brush().open(page, figure, key)?;
        writeln!(page.content, "q 1 0 0 -1 0 {} cm", pt(page.height))?;
        page.content.push_str(&placed.commands);
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    fn rendered(
        &mut self,
        page: &mut Page,
        object: ObjectId,
        (picture, frame, style): (&Picture, &Rect, &DrawingStyle),
        visible: &Rect,
        (figure, key): (Option<Node>, Key),
    ) -> Result<()> {
        let failed = |error: RenderError| match error {
            RenderError::Image(source) => PdfError::Image { object, source },
            _ => PdfError::ResourceLimit,
        };
        let [left, top] = [visible.left, visible.top].map(|v| (v * DENSITY).floor());
        let width = ((visible.right * DENSITY).ceil() - left).max(1.);
        let height = ((visible.bottom * DENSITY).ceil() - top).max(1.);
        let mut canvas =
            GlyphCanvas::filled(width as u32, height as u32, [0; 4]).map_err(failed)?;
        let place = Rect {
            left: frame.left * DENSITY - left,
            top: frame.top * DENSITY - top,
            right: frame.right * DENSITY - left,
            bottom: frame.bottom * DENSITY - top,
        };
        let flips = [style.flip_x, style.flip_y];
        canvas
            .picture(
                picture,
                place,
                style.angle,
                flips,
                self.subsets.fonts(),
                Medium::Paper,
            )
            .map_err(failed)?;
        let id = image::surface(&mut self.out, &canvas.into_image())?;
        page.picture(id);
        self.brush().open(page, figure, key)?;
        writeln!(
            page.content,
            "q {} 0 0 {} {} {} cm /Im{id} Do Q\nEMC",
            points(width / DENSITY),
            points(-height / DENSITY),
            points(left / DENSITY),
            points((top + height) / DENSITY)
        )?;
        Ok(())
    }
}
