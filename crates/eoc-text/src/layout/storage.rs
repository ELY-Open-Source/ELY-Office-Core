use std::fmt;
use std::ops::{Deref, DerefMut};

use super::{Glyph, LayoutError};

#[derive(Clone, Default)]
enum Store {
    #[default]
    Empty,
    One([Glyph; 1]),
    Many(Vec<Glyph>),
}

/// Glyphs of one cluster. A single glyph stays inline, without a heap block for each character.
#[derive(Clone, Default)]
pub struct Glyphs(Store);

impl Glyphs {
    pub fn as_slice(&self) -> &[Glyph] {
        self
    }

    pub fn push(&mut self, glyph: Glyph) {
        self.0 = match std::mem::take(&mut self.0) {
            Store::Empty => Store::One([glyph]),
            Store::One([first]) => Store::Many(vec![first, glyph]),
            Store::Many(mut glyphs) => {
                glyphs.push(glyph);
                Store::Many(glyphs)
            }
        };
    }

    pub(super) fn prepend(&mut self, front: Self) {
        let back = std::mem::replace(self, front);
        self.extend(back.iter().cloned());
    }

    pub(crate) fn try_reserve_exact(&mut self, count: usize) -> Result<(), LayoutError> {
        if self.len() + count < 2 {
            return Ok(());
        }
        let mut glyphs = Vec::new();
        glyphs
            .try_reserve_exact(self.len() + count)
            .map_err(|_| LayoutError::ResourceLimit)?;
        glyphs.extend_from_slice(self);
        self.0 = Store::Many(glyphs);
        Ok(())
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        match &self.0 {
            Store::Many(glyphs) => glyphs.capacity() * size_of::<Glyph>() + 16,
            _ => 0,
        }
    }
}

impl Deref for Glyphs {
    type Target = [Glyph];

    fn deref(&self) -> &[Glyph] {
        match &self.0 {
            Store::Empty => &[],
            Store::One(glyph) => glyph,
            Store::Many(glyphs) => glyphs,
        }
    }
}

impl DerefMut for Glyphs {
    fn deref_mut(&mut self) -> &mut [Glyph] {
        match &mut self.0 {
            Store::Empty => &mut [],
            Store::One(glyph) => glyph,
            Store::Many(glyphs) => glyphs,
        }
    }
}

impl Extend<Glyph> for Glyphs {
    fn extend<T: IntoIterator<Item = Glyph>>(&mut self, glyphs: T) {
        for glyph in glyphs {
            self.push(glyph);
        }
    }
}

impl<'a> IntoIterator for &'a Glyphs {
    type Item = &'a Glyph;
    type IntoIter = std::slice::Iter<'a, Glyph>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Glyphs {
    type Item = &'a mut Glyph;
    type IntoIter = std::slice::IterMut<'a, Glyph>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl Eq for Glyphs {}

impl PartialEq for Glyphs {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<const N: usize> PartialEq<[Glyph; N]> for Glyphs {
    fn eq(&self, other: &[Glyph; N]) -> bool {
        **self == *other
    }
}

impl fmt::Debug for Glyphs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}
