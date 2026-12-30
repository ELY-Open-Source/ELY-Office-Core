use super::*;
use PlaceholderKind::{Body, Date, Footer, Header, SlideImage, SlideNumber};
use std::sync::LazyLock;

static DEFAULTS: LazyLock<Master> = LazyLock::new(Master::default);

pub(super) fn source<'a>(
    model: &'a Model,
    slide: SlideId,
    options: &Options,
) -> Result<Option<&'a SlidePaper>> {
    Ok(match options.mode {
        Mode::Slides => None,
        Mode::Notes => Some(model.notes_layout(slide)?),
        Mode::Handouts { .. } => Some(model.handout_master()),
    })
}

fn visible(paper: Option<&SlidePaper>, kind: PlaceholderKind) -> bool {
    paper
        .and_then(|p| p.fields.get(&kind))
        .is_none_or(|field| field.visibility != Some(false) && field.format.hidden != Some(true))
}

pub(in crate::show) fn renders_slide(
    model: &Model,
    id: SlideId,
    options: &Options,
) -> Result<bool> {
    Ok(visible(source(model, id, options)?, SlideImage))
}

fn use_frames(options: &Options) -> bool {
    let master = &options.master;
    !options.override_master
        && master.paper == DEFAULTS.paper
        && master.margins_emu == DEFAULTS.margins_emu
        && master.gap_emu == DEFAULTS.gap_emu
}

impl Area {
    fn frame(size: SlideSize, frame: SlideRect) -> Result<Self> {
        let valid = |at: i64, span, total| {
            at >= 0 && span > 0 && (at as u64).checked_add(span).is_some_and(|n| n <= total)
        };
        if !valid(frame.left_emu, frame.width_emu, size.width_emu)
            || !valid(frame.top_emu, frame.height_emu, size.height_emu)
        {
            return Err(Error::InvalidLayout);
        }
        Ok(Self {
            x: frame.left_emu,
            y: frame.top_emu,
            w: frame.width_emu as i64,
            h: frame.height_emu as i64,
        })
    }
}

pub(super) fn thumbnails(
    paper: Option<&SlidePaper>,
    size: SlideSize,
    options: &Options,
) -> Result<Vec<Area>> {
    let Mode::Handouts { per_page, order } = options.mode else {
        return Ok(Vec::new());
    };
    let Some(paper) =
        paper.filter(|p| p.thumbnails.len() == usize::from(per_page) && use_frames(options))
    else {
        return Ok(Vec::new());
    };
    let mut frames = paper
        .thumbnails
        .iter()
        .map(|&s| Area::frame(size, s))
        .collect::<Result<Vec<_>>>()?;
    frames.sort_by_key(|f| match order {
        Order::AcrossThenDown => (f.y, f.x),
        Order::DownThenAcross => (f.x, f.y),
    });
    if frames
        .windows(2)
        .any(|pair| pair[0].x == pair[1].x && pair[0].y == pair[1].y)
    {
        return Err(Error::InvalidLayout);
    }
    Ok(frames)
}

pub(super) fn body(paper: Option<&SlidePaper>) -> bool {
    visible(paper, Body)
}

pub(super) fn frame(
    paper: Option<&SlidePaper>,
    kind: PlaceholderKind,
    size: SlideSize,
    options: &Options,
) -> Result<Option<Area>> {
    if !use_frames(options) || !visible(paper, kind) {
        return Ok(None);
    }
    paper
        .and_then(|p| p.field(kind)?.frame)
        .map(|f| Area::frame(size, f))
        .transpose()
}

pub(super) fn notes(
    paper: Option<&SlidePaper>,
    page: &Page,
    area: Area,
    options: &Options,
    comments: bool,
) -> Result<(Option<Area>, Area)> {
    let image = frame(paper, SlideImage, page.size, options)?;
    let body = frame(paper, Body, page.size, options)?;
    if !visible(paper, SlideImage) {
        return Ok((None, body.unwrap_or(area)));
    }
    if !comments && !visible(paper, Body) {
        return Ok((Some(image.unwrap_or(area)), area));
    }
    let gap = options.master.gap_emu as i64;
    let pair = match (image, body) {
        (Some(picture), Some(text)) => (picture, text),
        (Some(picture), None) => {
            let y = (picture.y + picture.h + gap).clamp(area.y, area.y + area.h);
            (
                picture,
                Area {
                    y,
                    h: area.y + area.h - y,
                    ..area
                },
            )
        }
        (None, Some(text)) => {
            let h = (text.y - gap - area.y).min(area.h);
            (Area { h, ..area }, text)
        }
        (None, None) => area.split(true, gap)?,
    };
    if pair.0.h <= 0 || pair.1.h < 0 {
        return Err(Error::InvalidLayout);
    }
    Ok((Some(pair.0), pair.1))
}

impl Plan<'_> {
    pub(super) fn headers(
        &mut self,
        page: &mut Page,
        area: &mut Area,
        paper: Option<&SlidePaper>,
        number: i64,
        physical: usize,
    ) -> Result<()> {
        let master = &self.options.master;
        let field = |kind| {
            paper
                .filter(|_| visible(paper, kind))
                .and_then(|p| p.field(kind))
        };
        let text = |kind| {
            field(kind)
                .and_then(|item| item.text.as_deref())
                .unwrap_or("")
        };
        let header = if master.header.is_empty() {
            text(Header)
        } else {
            &master.header
        };
        let mut footer = if master.footer.is_empty() {
            text(Footer)
        } else {
            &master.footer
        }
        .to_owned();
        let mut page_number = String::new();
        if field(SlideNumber).is_some() {
            page_number = if master.number_pages {
                physical.to_string()
            } else {
                number.to_string()
            };
        } else if master.number_pages {
            if !footer.is_empty() {
                footer.push(' ');
            }
            footer.push_str(&physical.to_string());
        }
        for (kind, text) in [
            (Header, header),
            (Date, text(Date)),
            (Footer, &footer),
            (SlideNumber, &page_number),
        ] {
            if text.is_empty() {
                continue;
            }
            let fixed = frame(paper, kind, page.size, self.options)?;
            let lines = self.lines(text, fixed.unwrap_or(*area).w, field(kind))?;
            let height = lines
                .iter()
                .try_fold(0i64, |sum, l| sum.checked_add(l.line.thickness))
                .ok_or(Error::Limit)?;
            let header = matches!(kind, Header | Date);
            let (x, mut y) = if let Some(f) = fixed {
                if height > f.h {
                    return Err(Error::InvalidLayout);
                }
                (f.x, f.y)
            } else {
                let margin = height
                    .checked_add(master.gap_emu as i64)
                    .ok_or(Error::Limit)?;
                if margin >= area.h {
                    return Err(Error::InvalidLayout);
                }
                let top = if header {
                    area.y
                } else {
                    area.y + area.h - height
                };
                if header {
                    area.y += margin;
                }
                area.h -= margin;
                (area.x, top)
            };
            let target = if header {
                &mut page.header
            } else {
                &mut page.footer
            };
            for mut line in lines {
                line.x = x;
                line.baseline = y + line.line.ascent;
                y += line.line.thickness;
                target.push(line);
            }
        }
        Ok(())
    }
}
