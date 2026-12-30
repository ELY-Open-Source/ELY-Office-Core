use super::{ModelError, Result, SlideRect, SlideResize, SlideSize, SlideViewport};

pub(super) struct Scale {
    numerator: i128,
    denominator: i128,
    offset: [i128; 2],
}

fn rounded(value: i128, divisor: i128) -> i128 {
    (value + value.signum() * (divisor / 2)) / divisor
}

fn dimensions(size: SlideSize) -> Result<[i128; 2]> {
    SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: size.width_emu,
        height_emu: size.height_emu,
    }
    .validate()?;
    Ok([size.width_emu.into(), size.height_emu.into()])
}

impl Scale {
    pub(super) fn new(source: SlideSize, target: SlideSize, mode: SlideResize) -> Result<Self> {
        let old = dimensions(source)?;
        let new = dimensions(target)?;
        let compare = new[0] * old[1] <= new[1] * old[0];
        let axis = usize::from(compare != (mode == SlideResize::Fit));
        let numerator = new[axis];
        let denominator = old[axis];
        // The screen viewport retains the fractional centering offset.
        let offset = [0, 1].map(|i| new[i] * denominator - old[i] * numerator);
        Ok(Self {
            numerator,
            denominator,
            offset,
        })
    }

    pub(super) fn screen(source: SlideSize, width: u32, height: u32) -> Result<SlideViewport> {
        let target = SlideSize {
            width_emu: width.into(),
            height_emu: height.into(),
        };
        let fit = Self::new(source, target, SlideResize::Fit)?;
        let px = |n: i128| n as f64 / fit.denominator as f64;
        Ok(SlideViewport {
            left_px: px(fit.offset[0]) / 2.,
            top_px: px(fit.offset[1]) / 2.,
            width_px: px(i128::from(source.width_emu) * fit.numerator),
            height_px: px(i128::from(source.height_emu) * fit.numerator),
            pixels_per_emu: fit.ratio(),
        })
    }

    pub(super) fn ratio(&self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }

    pub(super) fn unit(&self) -> bool {
        self.numerator == self.denominator
    }

    pub(super) fn distance<T: Into<i128> + TryFrom<i128>>(&self, value: T) -> Result<T> {
        T::try_from(rounded(value.into() * self.numerator, self.denominator))
            .map_err(|_| ModelError::InvalidLocation)
    }

    // Anchor all document coordinates to the same integer EMU origin, including guides.
    fn origin(&self, axis: usize) -> i128 {
        rounded(self.offset[axis], 2 * self.denominator)
    }

    pub(super) fn coordinate(&self, value: i64, axis: usize) -> Result<i64> {
        i64::try_from(self.origin(axis) + self.distance(i128::from(value))?)
            .map_err(|_| ModelError::InvalidLocation)
    }

    pub(super) fn rect(&self, original: SlideRect, local: bool) -> Result<SlideRect> {
        self.frame(original, local, false)
    }

    pub(super) fn frame(
        &self,
        original: SlideRect,
        local: bool,
        connector: bool,
    ) -> Result<SlideRect> {
        original.validate()?;
        let span = |start: i64, size: u64, axis| -> Result<(i64, u64)> {
            if !connector && self.distance(size)? == 0 {
                return Err(ModelError::InvalidLocation);
            }
            // Project shared edges identically, even when both start and size end in half an EMU.
            let start = i128::from(start);
            let end = start + i128::from(size);
            let mut first = self.distance(start)?;
            let last = self.distance(end)?;
            let extent = last - first;
            if extent == 0 {
                // Keep the one-EMU interval containing the midpoint when both edges coincide.
                first = ((start + end) * self.numerator).div_euclid(2 * self.denominator);
            }
            let origin = if local { 0 } else { self.origin(axis) };
            Ok((
                i64::try_from(origin + first).map_err(|_| ModelError::InvalidLocation)?,
                u64::try_from(extent.max(1)).map_err(|_| ModelError::InvalidLocation)?,
            ))
        };
        let (left_emu, width_emu) = span(original.left_emu, original.width_emu, 0)?;
        let (top_emu, height_emu) = span(original.top_emu, original.height_emu, 1)?;
        let result = SlideRect {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
        };
        result.validate()?;
        Ok(result)
    }
}
