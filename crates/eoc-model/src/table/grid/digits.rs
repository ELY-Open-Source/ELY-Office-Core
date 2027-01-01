//! Column widths counted in digits of a workbook's default font, seven logical pixels for each.
use crate::EMU_PER_LOGICAL_PX;

const PARTS: u64 = 256;
const PIXELS: u64 = 7;
const PIXEL: u64 = EMU_PER_LOGICAL_PX as u64;

/// The stored width of a number of 1/256 digits. What Excel writes for whole pixels stays whole pixels.
pub fn width_from_digits(parts: u64) -> Option<u64> {
    let scaled = parts.checked_mul(PIXELS)?;
    let pixels = scaled.div_ceil(PARTS);
    if pixels * PARTS / PIXELS == parts {
        return pixels.checked_mul(PIXEL);
    }
    Some((scaled.checked_mul(PIXEL)? + PARTS / 2) / PARTS)
}

/// The 1/256 digits of a stored width, cut off for whole pixels and the nearest for others.
pub fn digits_from_width(emu: u64) -> Option<u64> {
    if emu.is_multiple_of(PIXEL) {
        return Some((emu / PIXEL).checked_mul(PARTS)? / PIXELS);
    }
    let digit = PIXELS * PIXEL;
    Some((emu.checked_mul(PARTS)? + digit / 2) / digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_width_of_a_file_returns_and_whole_pixels_stay_whole() {
        for parts in 1..=256 * PARTS {
            let width = width_from_digits(parts).unwrap();
            assert_eq!(digits_from_width(width), Some(parts));
        }
        for pixels in 1..=256 * PIXELS {
            let parts = digits_from_width(pixels * PIXEL).unwrap();
            assert_eq!(width_from_digits(parts), Some(pixels * PIXEL));
        }
        // 8.43 digits are 59.01 pixels, 11.42578125 is how Excel writes 80 pixels.
        assert_eq!(width_from_digits(2158), Some(562_049));
        assert_eq!(width_from_digits(2925), Some(80 * PIXEL));
        assert_eq!(width_from_digits(u64::MAX), None);
        assert_eq!(digits_from_width(u64::MAX), None);
    }
}
