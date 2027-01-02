//! How many pixels of a picture make one inch, as its file states it.
use super::ImageFormat;

/// What Office takes for a picture that states nothing.
const USUAL: f64 = 96.;
const INCH_IN_METERS: f64 = 0.0254;

fn png(bytes: &[u8]) -> Option<[f64; 2]> {
    let mut rest = bytes.get(8..)?;
    loop {
        let length = u32::from_be_bytes(*rest.first_chunk()?) as usize;
        let name = rest.get(4..8)?;
        if name == b"IDAT" {
            return None;
        }
        if name == b"pHYs" {
            let data: &[u8; 9] = rest.get(8..)?.first_chunk()?;
            let side = |at: usize| {
                let value = [data[at], data[at + 1], data[at + 2], data[at + 3]];
                f64::from(u32::from_be_bytes(value)) * INCH_IN_METERS
            };
            return (data[8] == 1).then(|| [side(0), side(4)]);
        }
        rest = rest.get(length.checked_add(12)?..)?;
    }
}

fn jpeg(bytes: &[u8]) -> Option<[f64; 2]> {
    let mut rest = bytes.get(2..)?;
    loop {
        let [255, marker, high, low] = *rest.first_chunk()? else {
            return None;
        };
        let data = rest.get(4..2 + usize::from(u16::from_be_bytes([high, low])))?;
        if marker == 0xe0 && data.starts_with(b"JFIF\0") {
            let side = |at: usize| {
                Some(f64::from(u16::from_be_bytes(
                    *data.get(at..)?.first_chunk()?,
                )))
            };
            let factor = match data.get(7)? {
                1 => 1.,
                2 => 2.54,
                _ => return None,
            };
            return Some([side(8)? * factor, side(10)? * factor]);
        }
        if marker == 0xda {
            return None;
        }
        rest = &rest[4 + data.len()..];
    }
}

fn bitmap(bytes: &[u8]) -> Option<[f64; 2]> {
    let side = |at: usize| {
        let value = i32::from_le_bytes(*bytes.get(at..)?.first_chunk()?);
        Some(f64::from(value) * INCH_IN_METERS)
    };
    (*bytes.get(14)? >= 40).then_some(())?;
    Some([side(38)?, side(42)?])
}

/// Pixels for each inch across and down.
pub fn picture_density(bytes: &[u8]) -> [f64; 2] {
    let found = match ImageFormat::detect(bytes) {
        Ok(ImageFormat::Png) => png(bytes),
        Ok(ImageFormat::Jpeg) => jpeg(bytes),
        Ok(ImageFormat::Bmp) => bitmap(bytes),
        _ => None,
    };
    // PNG counts in meters, so that 96 comes as 96.012. PowerPoint sets such tiles for 96, and all
    // others for what the file states.
    let usual = |side: f64| if side.round() == USUAL { USUAL } else { side };
    found
        .map(|sides| sides.map(usual))
        .filter(|sides| sides.iter().all(|&side| side >= 1.))
        .unwrap_or([USUAL; 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_comes_from_the_file_or_is_the_usual_one() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x02tEXtab\0\0\0\0".to_vec();
        png.extend(b"\0\0\0\x09pHYs");
        png.extend(7_559u32.to_be_bytes());
        png.extend(3_780u32.to_be_bytes());
        png.extend([1, 0, 0, 0, 0]);
        let [across, down] = picture_density(&png);
        assert!((across - 191.9986).abs() < 1e-6, "{across}");
        assert_eq!(down, 96.);
        for length in 0..png.len() {
            picture_density(&png[..length]);
        }
        let jpeg = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\x01\x01\x2c\0\x48\0\0";
        assert_eq!(picture_density(jpeg), [300., 72.]);
        for length in 0..jpeg.len() {
            picture_density(&jpeg[..length]);
        }
        assert_eq!(picture_density(b"\xff\xd8\xff\xda\0\x02"), [96.; 2]);
        assert_eq!(picture_density(b"GIF89a"), [96.; 2]);
    }
}
