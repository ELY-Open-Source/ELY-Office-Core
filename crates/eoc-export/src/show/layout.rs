use super::*;
use eoc_model::{EMU_PER_PT, PaperPlaceholder, PlaceholderKind, SlidePaper};
use eoc_text::Paragraph;
use std::collections::VecDeque;

const MAX_SIDE: u64 = (14_400 * EMU_PER_PT) as u64;

mod paper;
pub(super) use paper::renders_slide;

fn valid(value: SlideSize) -> bool {
    (1..=MAX_SIDE).contains(&value.width_emu) && (1..=MAX_SIDE).contains(&value.height_emu)
}

pub(super) fn validate(size: SlideSize, options: &Options) -> Result<()> {
    if !valid(size) || options.master.gap_emu > MAX_SIDE {
        return Err(Error::InvalidLayout);
    }
    if !matches!(options.mode, Mode::Slides) {
        let paper = options.master.paper;
        let [top, right, bottom, left] = options.master.margins_emu;
        if !valid(paper)
            || top.saturating_add(bottom) >= paper.height_emu
            || left.saturating_add(right) >= paper.width_emu
        {
            return Err(Error::InvalidLayout);
        }
    }
    if let Mode::Handouts { per_page, .. } = options.mode
        && !matches!(per_page, 1 | 2 | 3 | 4 | 6 | 9)
    {
        return Err(Error::InvalidLayout);
    }
    Ok(())
}

pub(super) fn check_line(line: &LineBox, remaining: &mut usize) -> Result<()> {
    charge_line(line, remaining)?;
    let mut glyphs = line.clusters.iter().flat_map(|cluster| &cluster.glyphs);
    if glyphs.any(|glyph| glyph.id == 0) {
        return Err(Error::MissingGlyph);
    }
    Ok(())
}

pub(super) fn charge_line(line: &LineBox, remaining: &mut usize) -> Result<()> {
    charge(
        remaining,
        size_of::<Line>() + std::mem::size_of_val(line.clusters.as_slice()),
    )?;
    for cluster in &line.clusters {
        charge(remaining, std::mem::size_of_val(cluster.glyphs.as_slice()))?;
        charge(remaining, std::mem::size_of_val(cluster.axes.as_ref()))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Area {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl Area {
    fn place(self, content: SlideSize, slide: SlideId) -> Result<Placement> {
        let w = content.width_emu as i64;
        let h = content.height_emu as i64;
        let width = self.w.min(w * self.h / h);
        let height = self.h.min(h * self.w / w);
        if width <= 0 || height <= 0 {
            return Err(Error::InvalidLayout);
        }
        let bounds = SlideRect {
            left_emu: self.x + (self.w - width) / 2,
            top_emu: self.y + (self.h - height) / 2,
            width_emu: width as u64,
            height_emu: height as u64,
        };
        Ok(Placement { slide, bounds })
    }

    fn slot(self, mode: Mode, index: usize, gap: i64) -> Result<Self> {
        let Mode::Handouts { per_page, order } = mode else {
            return Ok(self);
        };
        let (mut cols, mut rows) = match per_page {
            1 => (1, 1),
            2 => (1, 2),
            3 => (1, 3),
            4 => (2, 2),
            6 => (2, 3),
            9 => (3, 3),
            _ => return Err(Error::InvalidLayout),
        };
        if self.w > self.h {
            std::mem::swap(&mut cols, &mut rows);
        }
        let index = index as i64;
        let (col, row) = match order {
            Order::AcrossThenDown => (index % cols, index / cols),
            Order::DownThenAcross => (index / rows, index % rows),
        };
        let w = (self.w - gap * (cols - 1)) / cols;
        let h = (self.h - gap * (rows - 1)) / rows;
        if w <= 0 || h <= 0 {
            return Err(Error::InvalidLayout);
        }
        Ok(Self {
            x: self.x + (w + gap) * col,
            y: self.y + (h + gap) * row,
            w,
            h,
        })
    }

    fn split(self, notes: bool, gap: i64) -> Result<(Self, Self)> {
        let (slide, text) = if notes {
            let h = (self.h - gap) / 2;
            (
                Self { h, ..self },
                Self {
                    y: self.y + h + gap,
                    h: self.h - h - gap,
                    ..self
                },
            )
        } else {
            let w = (self.w - gap) * 2 / 3;
            (
                Self { w, ..self },
                Self {
                    x: self.x + w + gap,
                    w: self.w - w - gap,
                    ..self
                },
            )
        };
        if slide.w <= 0 || text.w <= 0 || slide.h <= 0 || text.h <= 0 {
            return Err(Error::InvalidLayout);
        }
        Ok((slide, text))
    }
}

pub(super) struct Plan<'a> {
    pub options: &'a Options,
    pub fonts: &'a mut Fonts,
    pub size: SlideSize,
    pub issues: &'a mut Vec<FontIssue>,
    pub remaining: &'a mut usize,
    pub cancelled: &'a mut dyn FnMut() -> bool,
}

impl Plan<'_> {
    fn lines(
        &mut self,
        source: &str,
        width: i64,
        field: Option<&PaperPlaceholder>,
    ) -> Result<VecDeque<Line>> {
        if source.is_empty() {
            return Ok(VecDeque::new());
        }
        checkpoint(self.cancelled)?;
        charge(self.remaining, source.len())?;
        let text: Arc<str> = source.into();
        let master = &self.options.master;
        let native = field
            .filter(|_| master.text == TextStyle::default())
            .map(|f| eoc_render::text_style(&master.text, &f.format));
        let style = native.as_ref().unwrap_or(&master.text);
        let color = field
            .filter(|_| master.color == [0; 3])
            .and_then(|f| f.format.color_rgb)
            .unwrap_or(master.color);
        let settings = Paragraph::new(width, style.size_emu);
        let layout = self.fonts.layout(&text, style, &[], &settings)?;
        self.issues.extend(layout.issues);
        let mut lines = VecDeque::new();
        for line in layout.lines {
            check_line(&line, self.remaining)?;
            if line.advance > width || line.thickness <= 0 {
                return Err(Error::InvalidLayout);
            }
            lines.push_back(Line {
                text: text.clone(),
                line,
                x: 0,
                baseline: 0,
                color,
            });
        }
        Ok(lines)
    }

    fn sheet(
        &mut self,
        model: &Model,
        slide: SlideId,
        index: usize,
        continuation: Option<SlideId>,
    ) -> Result<(Page, Area)> {
        checkpoint(self.cancelled)?;
        charge(self.remaining, size_of::<Page>())?;
        let master = &self.options.master;
        let native = self.options.mode == Mode::Slides;
        let paper =
            paper::source(model, slide, self.options)?.filter(|_| !self.options.override_master);
        let size = if native {
            self.size
        } else if self.options.override_master || master.paper != Master::default().paper {
            master.paper
        } else {
            paper
                .and_then(|p| p.size)
                .or(model.slide_setup().notes_size)
                .unwrap_or(master.paper)
        };
        if !valid(size) {
            return Err(Error::InvalidLayout);
        }
        let mut page = Page {
            size,
            slides: Vec::new(),
            continuation,
            background: if native {
                None
            } else {
                master
                    .background
                    .or_else(|| paper.and_then(|p| p.background))
            },
            header: Vec::new(),
            footer: Vec::new(),
            annotations: BTreeMap::new(),
        };
        let mut area = Area {
            x: 0,
            y: 0,
            w: size.width_emu as i64,
            h: size.height_emu as i64,
        };
        if native {
            return Ok((page, area));
        }
        let [top, right, bottom, left] = master.margins_emu.map(|n| n as i64);
        area.x = left;
        area.y = top;
        area.w -= right + left;
        area.h -= bottom + top;
        if area.w <= 0 || area.h <= 0 {
            return Err(Error::InvalidLayout);
        }
        let number = if self.options.mode == Mode::Notes {
            model.slide_number(slide)?
        } else {
            (index + 1) as i64
        };
        self.headers(&mut page, &mut area, paper, number, index + 1)?;
        Ok((page, area))
    }

    fn flow(page: &mut Page, id: SlideId, slot: Area, lines: &mut VecDeque<Line>) -> Result<()> {
        let mut y = slot.y;
        while let Some(line) = lines.front() {
            if line.line.advance > slot.w {
                return Err(Error::InvalidLayout);
            }
            let height = line.line.thickness;
            if height > slot.y + slot.h - y {
                break;
            }
            let mut line = lines.pop_front().ok_or(Error::InvalidLayout)?;
            line.x = slot.x;
            line.baseline = y + line.line.ascent;
            y += height;
            page.annotations.entry(id).or_default().push(line);
        }
        Ok(())
    }

    pub fn build<'m>(
        &mut self,
        model: &'m Model,
        selected: &[SlideId],
        mut comments: BTreeMap<SlideId, Vec<&'m str>>,
    ) -> Result<Vec<Page>> {
        let mode = self.options.mode;
        let gap = self.options.master.gap_emu as i64;
        let per = match mode {
            Mode::Handouts { per_page, .. } => usize::from(per_page),
            _ => 1,
        };
        let mut result = Vec::new();
        let mut cursor = 0;
        while cursor < selected.len() {
            let first = selected[cursor];
            let paper = paper::source(model, first, self.options)?;
            let (mut page, area) = self.sheet(model, first, result.len(), None)?;
            let slots = paper::thumbnails(paper, page.size, self.options)?;
            let mut pending = Vec::new();
            for index in 0..per {
                let Some(&slide) = selected.get(cursor) else {
                    break;
                };
                if index != 0 && self.options.break_before.contains(&slide) {
                    break;
                }
                cursor += 1;
                let entries = comments.remove(&slide).unwrap_or_default();
                let (image, text) = if mode == Mode::Notes {
                    paper::notes(paper, &page, area, self.options, !entries.is_empty())?
                } else {
                    let slot = if let Some(&frame) = slots.get(index) {
                        frame
                    } else {
                        area.slot(mode, index, gap)?
                    };
                    if !renders_slide(model, slide, self.options)? {
                        (None, slot)
                    } else if entries.is_empty() {
                        (Some(slot), slot)
                    } else {
                        let (image, text) = slot.split(false, gap)?;
                        (Some(image), text)
                    }
                };
                let mut lines = VecDeque::new();
                if mode == Mode::Notes && paper::body(paper) {
                    let field = paper
                        .filter(|_| !self.options.override_master)
                        .and_then(|p| p.field(PlaceholderKind::Body));
                    lines.append(&mut self.lines(model.slide_notes(slide)?, text.w, field)?);
                }
                for paragraph in entries {
                    lines.append(&mut self.lines(paragraph, text.w, None)?);
                }
                Self::flow(&mut page, slide, text, &mut lines)?;
                if !lines.is_empty() {
                    pending.push((slide, lines));
                }
                if let Some(image) = image {
                    page.slides.push(image.place(self.size, slide)?);
                }
            }
            result.push(page);
            for (slide, mut lines) in pending {
                while !lines.is_empty() {
                    let (mut page, mut area) =
                        self.sheet(model, slide, result.len(), Some(slide))?;
                    if mode == Mode::Notes
                        && let Some(body) =
                            paper::frame(paper, PlaceholderKind::Body, page.size, self.options)?
                    {
                        area = body;
                    }
                    let before = lines.len();
                    Self::flow(&mut page, slide, area, &mut lines)?;
                    if lines.len() == before {
                        return Err(Error::InvalidLayout);
                    }
                    result.push(page);
                }
            }
        }
        Ok(result)
    }
}
