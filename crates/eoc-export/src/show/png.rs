use super::*;

// PNG 3 §5.5, §11 and RFC 1950/1951 stored blocks.
const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 0 {
                value >> 1
            } else {
                (value >> 1) ^ 0xedb8_8320
            };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
};

fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) -> Result<()> {
    if out.len() + data.len() + 12 > LIMIT {
        return Err(Error::Limit);
    }
    out.try_reserve(data.len() + 12).map_err(|_| Error::Limit)?;
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc = u32::MAX;
    for byte in tag.iter().chain(data) {
        crc = (crc >> 8) ^ CRC[usize::from(crc as u8 ^ byte)];
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
    Ok(())
}

pub(super) fn encode(
    image: ImagePage,
    dpi: u32,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    checkpoint(cancelled)?;
    let ppm = u32::try_from((u64::from(dpi) * 10_000 + 127) / 254)
        .map_err(|_| Error::InvalidResolution)?;
    let mut left = image.rgba.len() + image.height as usize;
    let blocks = left.div_ceil(usize::from(u16::MAX));
    let total = 85 + left + 17 * blocks;
    if total > LIMIT {
        return Err(Error::Limit);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.try_reserve_exact(total - out.len())
        .map_err(|_| Error::Limit)?;
    let mut header = image.width.to_be_bytes().to_vec();
    header.extend_from_slice(&image.height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header)?;
    chunk(&mut out, b"sRGB", &[0])?;
    let mut physical = ppm.to_be_bytes().to_vec();
    physical.extend_from_slice(&ppm.to_be_bytes());
    physical.push(1);
    chunk(&mut out, b"pHYs", &physical)?;
    let stride = image.width as usize * 4;
    let mut raw = image
        .rgba
        .chunks(stride)
        .flat_map(|line| std::iter::once(0).chain(line.iter().copied()));
    let mut block = Vec::with_capacity(u16::MAX as usize + 11);
    block.extend_from_slice(&[0x78, 0x01]);
    let (mut a, mut b) = (1u32, 0u32);
    while left > 0 {
        checkpoint(cancelled)?;
        let len = left.min(u16::MAX as usize) as u16;
        left -= len as usize;
        block.push(u8::from(left == 0));
        block.extend_from_slice(&len.to_le_bytes());
        block.extend_from_slice(&(!len).to_le_bytes());
        for v in raw.by_ref().take(len as usize) {
            a = (a + u32::from(v)) % 65_521;
            b = (b + a) % 65_521;
            block.push(v);
        }
        if left == 0 {
            block.extend_from_slice(&((b << 16) | a).to_be_bytes());
        }
        chunk(&mut out, b"IDAT", &block)?;
        block.clear();
    }
    chunk(&mut out, b"IEND", &[])?;
    checkpoint(cancelled)?;
    Ok(out)
}
