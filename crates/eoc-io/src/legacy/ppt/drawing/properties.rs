//! MS-ODRAW §§2.2.7–2.2.11, 2.3. Property values precede all complex payloads.
use std::collections::BTreeMap;

use eoc_model::{
    BoxDesign, BoxFit, BoxVertical, Crop, DrawingStyle, Fill, Picture, Shape, SlideObjectSettings,
    Stroke,
};

use super::super::deck::Palette;
use super::super::images::{self, Images};
use super::super::records::{Record, u16_at, u32_at, unicode};
use super::super::{ConversionEffect, Error, Result, Work};
use Error::InvalidPackage as Invalid;

#[derive(Default)]
pub(super) struct Properties<'a> {
    fields: BTreeMap<u16, u32>,
    complex: BTreeMap<u16, &'a [u8]>,
}

impl<'a> Properties<'a> {
    pub fn parse(&mut self, record: Record<'a>, work: &mut Work) -> Result<()> {
        if record.version != 3 {
            return Err(Invalid);
        }
        let (fields, mut tail) = record
            .body
            .split_at_checked(usize::from(record.instance) * 6)
            .ok_or(Invalid)?;
        let mut partial = false;
        for field in fields.as_chunks::<6>().0 {
            work.count()?;
            let key = u16_at(field, 0)?;
            let id = key & 0x3fff;
            let value = u32_at(field, 2)?;
            let complex = key & 0x8000 != 0;
            if complex {
                let mut len = value as usize;
                if matches!(id, 0x145 | 0x146) && tail.len() >= 6 {
                    // Some OfficeArt writers exclude the IMsoArray header from op.
                    let count = usize::from(u16_at(tail, 0)?);
                    let item = match u16_at(tail, 4)? {
                        0xfff0 => 4,
                        size => usize::from(size),
                    };
                    if count > 0 && len == count * item {
                        len = len.checked_add(6).ok_or(Invalid)?;
                    }
                }
                let (data, rest) = tail.split_at_checked(len).ok_or(Invalid)?;
                tail = rest;
                match id {
                    0x104 | 0x145 | 0x146 | 0x380 | 0x381 => {
                        if self.complex.insert(id, data).is_some() || self.fields.contains_key(&id)
                        {
                            return Err(Invalid);
                        }
                    }
                    _ => partial = true,
                }
                continue;
            }
            let supported = match id {
                4
                | 0x81..=0x85
                | 0x87
                | 0x100..=0x104
                | 0x140..=0x144
                | 0x180..=0x182
                | 0x1c0
                | 0x1c1
                | 0x1cb
                | 0x301 => true,
                0x7f | 0xbf | 0x1bf | 0x1ff | 0x3bf => {
                    let bit = match id {
                        0x7f => 6,
                        0xbf | 0x3bf => 1,
                        0x1bf => 4,
                        _ => 3,
                    };
                    partial |= (value >> 16) & !(1 << bit) != 0;
                    true
                }
                _ => false,
            };
            if !supported {
                partial = true;
                continue;
            }
            if (id == 0x104 && key & 0x4000 == 0 && value != 0)
                || self.fields.insert(id, value).is_some()
                || self.complex.contains_key(&id)
            {
                return Err(Invalid);
            }
        }
        if !tail.is_empty() {
            return Err(Invalid);
        }
        if partial {
            work.mark(record, ConversionEffect::Flatten)?;
        }
        Ok(())
    }

    pub fn get(&self, key: u16) -> Option<u32> {
        self.fields.get(&key).copied()
    }

    pub fn bytes(&self, key: u16) -> Option<&[u8]> {
        self.complex.get(&key).copied()
    }

    fn string(&self, key: u16, work: &mut Work) -> Result<String> {
        let Some(bytes) = self.bytes(key) else {
            return Ok(String::new());
        };
        if bytes.is_empty() {
            return Ok(String::new());
        }
        work.charge(bytes.len().saturating_mul(2))?;
        unicode(bytes.strip_suffix(&[0, 0]).ok_or(Invalid)?)
    }

    fn flag(&self, field: u16, bit: u32) -> Option<bool> {
        let raw = self.get(field)?;
        (raw & (1 << (bit + 16)) != 0).then_some(raw & (1 << bit) != 0)
    }

    pub fn settings(&self, work: &mut Work) -> Result<SlideObjectSettings> {
        Ok(SlideObjectSettings {
            name: self.string(0x380, work)?,
            hidden: self.flag(0x3bf, 1).unwrap_or(false),
            lock_position: self.flag(0x7f, 6).unwrap_or(false),
            ..Default::default()
        })
    }

    pub fn text(&self, design: &mut BoxDesign, record: Record<'_>, work: &mut Work) -> Result<()> {
        let p = &mut design.properties;
        let mut partial = false;
        for (margin, key) in p.margins.iter_mut().zip([0x82, 0x83, 0x84, 0x81]) {
            if let Some(value) = self.get(key) {
                if value <= 0x0132_f540 {
                    *margin = Some(u64::from(value));
                } else {
                    partial = true;
                }
            }
        }
        p.wrap = match self.get(0x85) {
            Some(0) => Some(true),
            Some(2) => Some(false),
            Some(_) => {
                partial = true;
                None
            }
            None => None,
        };
        if let Some(value) = self.get(0x87) {
            partial |= value > 2;
            p.vertical = match value {
                0 | 3 => Some(BoxVertical::Top),
                1 | 4 => Some(BoxVertical::Center),
                2 | 5 => Some(BoxVertical::Bottom),
                _ => None,
            };
        }
        p.fit = self.flag(0xbf, 1).map(|fit| {
            if fit {
                BoxFit::ResizeShape
            } else {
                BoxFit::None
            }
        });
        if partial {
            work.mark(record, ConversionEffect::Flatten)?;
        }
        Ok(())
    }

    fn color(&self, key: u16, default: u32, palette: Option<&Palette>) -> Option<[u8; 4]> {
        let [r, g, b, flags] = self.get(key).unwrap_or(default).to_le_bytes();
        let [r, g, b] = match flags {
            0 | 4 => [r, g, b],
            8 if g == 0 && b == 0 => *palette?.get(usize::from(r))?,
            _ => return None,
        };
        let opacity = self.get(key + 1).unwrap_or(65536);
        if opacity > 65536 {
            return None;
        }
        let alpha = ((opacity * 255 + 32768) / 65536) as u8;
        Some([r, g, b, alpha])
    }

    pub fn style(
        &self,
        flags: u32,
        shape: &Shape,
        record: Record<'_>,
        palette: Option<&Palette>,
        work: &mut Work,
    ) -> Result<DrawingStyle> {
        let degrees = i64::from(self.get(4).unwrap_or_default() as i32);
        let mut style = DrawingStyle {
            angle: ((degrees * 60000 + 32768 * degrees.signum()) / 65536) as i32,
            flip_x: flags & 0x40 != 0,
            flip_y: flags & 0x80 != 0,
            ..Default::default()
        };
        let mut partial = false;
        let preset = matches!(shape, Shape::Rectangle | Shape::Ellipse | Shape::Path(_));
        let fill = self
            .flag(0x1bf, 4)
            .unwrap_or(preset || self.get(0x181).is_some());
        if fill {
            if self.get(0x180).unwrap_or(0) == 0 {
                style.fill = self.color(0x181, 0x00ff_ffff, palette).map(Fill::Solid);
            }
            partial |= style.fill.is_none();
        } else if preset {
            style.fill = Some(Fill::Solid([0; 4]));
        }
        if self
            .flag(0x1ff, 3)
            .unwrap_or(preset || self.get(0x1c0).is_some() || self.get(0x1cb).is_some())
        {
            let width = self.get(0x1cb).unwrap_or(0x2535);
            if let Some(rgba) = self.color(0x1c0, 0, palette)
                && (1..=0x0132_f540).contains(&width)
            {
                style.stroke = Some(Stroke {
                    rgba,
                    width_emu: u64::from(width),
                });
            } else {
                partial = true;
            }
        }
        if partial {
            work.mark(record, ConversionEffect::Flatten)?;
        }
        Ok(style)
    }

    pub fn picture(
        &self,
        images: &mut Images<'_>,
        record: Record<'_>,
        work: &mut Work,
    ) -> Result<Option<Shape>> {
        let image = if let Some(bytes) = self.bytes(0x104) {
            images::embedded(bytes, work)?
        } else if let Some(index) = self.get(0x104).filter(|&n| n != 0) {
            images.get(index, work)?
        } else {
            None
        };
        let Some(data) = image else { return Ok(None) };
        let amount = |key| {
            let fixed = u64::from(self.get(key).unwrap_or(0));
            ((fixed * u64::from(Crop::SCALE) + 32768) / 65536).min(u64::from(Crop::SCALE)) as u32
        };
        let crop = match Crop::new(amount(0x102), amount(0x100), amount(0x103), amount(0x101)) {
            Ok(crop) => crop,
            Err(_) => {
                work.mark(record, ConversionEffect::Flatten)?;
                Crop::default()
            }
        };
        let alt_text = self.string(0x381, work)?;
        Ok(Some(Shape::Picture(Picture {
            data,
            crop,
            alt_text,
        })))
    }
}
