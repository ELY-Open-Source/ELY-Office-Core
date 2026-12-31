//! Reads container headers so that a host can register and match decoders without playing anything.
use super::Failure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Mp3,
    Wav,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// The profile, compatibility and level bytes of the avcC record.
    H264 {
        profile: u8,
        constraints: u8,
        level: u8,
    },
    /// The MPEG-4 audio object type.
    Aac {
        object: u8,
    },
    Mp3,
    Pcm {
        bits: u16,
    },
    Other([u8; 4]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Video {
        width: u32,
        height: u32,
        /// The average rate. Individual frames follow their own timestamps.
        frames_per_second: Option<f64>,
        variable: bool,
    },
    Audio {
        rate: u32,
        channels: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stream {
    pub codec: Codec,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub container: Container,
    pub duration_ms: Option<u64>,
    pub streams: Vec<Stream>,
}

impl Format {
    /// Formats every desktop release has to decode offline. A host failure here is never tolerable.
    pub fn required(&self) -> bool {
        !self.streams.is_empty()
            && self.streams.iter().all(|stream| match self.container {
                Container::Mp4 => matches!(stream.codec, Codec::H264 { .. } | Codec::Aac { .. }),
                Container::Mp3 => stream.codec == Codec::Mp3,
                Container::Wav => matches!(stream.codec, Codec::Pcm { .. }),
            })
    }
}

type Result<T> = std::result::Result<T, Failure>;

fn take(data: &[u8], at: usize, length: usize) -> Result<&[u8]> {
    at.checked_add(length)
        .and_then(|end| data.get(at..end))
        .ok_or(Failure::Corrupt)
}

fn be(data: &[u8], at: usize, length: usize) -> Result<u64> {
    Ok(take(data, at, length)?
        .iter()
        .fold(0, |value, &byte| value << 8 | u64::from(byte)))
}

fn le(data: &[u8], at: usize, length: usize) -> Result<u64> {
    Ok(take(data, at, length)?
        .iter()
        .rev()
        .fold(0, |value, &byte| value << 8 | u64::from(byte)))
}

fn milliseconds(units: u64, rate: u64) -> Result<u64> {
    if rate == 0 {
        return Err(Failure::Corrupt);
    }
    u64::try_from(u128::from(units) * 1000 / u128::from(rate)).map_err(|_| Failure::Corrupt)
}

/// None leaves an unknown container to the capabilities of the host.
pub fn inspect(data: &[u8]) -> Result<Option<Format>> {
    if data.get(4..8) == Some(b"ftyp") {
        return mp4(data).map(Some);
    }
    if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE") {
        return wav(data).map(Some);
    }
    if data.starts_with(b"ID3") || data.get(..4).is_some_and(|head| frame(head).is_some()) {
        return mp3(data).map(Some);
    }
    Ok(None)
}

struct Boxes<'a> {
    data: &'a [u8],
}

impl<'a> Boxes<'a> {
    fn next(&mut self) -> Result<Option<([u8; 4], &'a [u8])>> {
        if self.data.is_empty() {
            return Ok(None);
        }
        let size = be(self.data, 0, 4)?;
        let kind = take(self.data, 4, 4)?
            .try_into()
            .map_err(|_| Failure::Corrupt)?;
        let (head, size) = match size {
            0 => (8, self.data.len() as u64),
            1 => (16, be(self.data, 8, 8)?),
            size => (8, size),
        };
        let size = usize::try_from(size).map_err(|_| Failure::Corrupt)?;
        let length = size.checked_sub(head).ok_or(Failure::Corrupt)?;
        let body = take(self.data, head, length)?;
        self.data = &self.data[size..];
        Ok(Some((kind, body)))
    }

    fn find(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
        let mut boxes = Boxes { data };
        while let Some((name, body)) = boxes.next()? {
            if &name == kind {
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    fn path(mut data: &'a [u8], kinds: &[&[u8; 4]]) -> Result<&'a [u8]> {
        for kind in kinds {
            data = Self::find(data, kind)?.ok_or(Failure::Corrupt)?;
        }
        Ok(data)
    }
}

/// Version 1 headers use 64-bit times.
fn times(body: &[u8]) -> Result<(u64, u64)> {
    match be(body, 0, 1)? {
        0 => Ok((be(body, 12, 4)?, be(body, 16, 4)?)),
        1 => Ok((be(body, 20, 4)?, be(body, 24, 8)?)),
        _ => Err(Failure::Corrupt),
    }
}

fn mp4(data: &[u8]) -> Result<Format> {
    let movie = Boxes::path(data, &[b"moov"])?;
    let (scale, length) = times(Boxes::path(movie, &[b"mvhd"])?)?;
    let mut streams = Vec::new();
    let mut boxes = Boxes { data: movie };
    while let Some((kind, body)) = boxes.next()? {
        if &kind == b"trak"
            && let Some(stream) = track(body)?
        {
            streams.push(stream);
        }
    }
    Ok(Format {
        container: Container::Mp4,
        duration_ms: (length != 0 && length != u64::from(u32::MAX) && length != u64::MAX)
            .then(|| milliseconds(length, scale))
            .transpose()?,
        streams,
    })
}

fn track(body: &[u8]) -> Result<Option<Stream>> {
    let media = Boxes::path(body, &[b"mdia"])?;
    let handler = Boxes::path(media, &[b"hdlr"])?;
    let kind = take(handler, 8, 4)?;
    if kind != b"vide" && kind != b"soun" {
        return Ok(None);
    }
    let (scale, _) = times(Boxes::path(media, &[b"mdhd"])?)?;
    let table = Boxes::path(media, &[b"minf", b"stbl"])?;
    let list = Boxes::path(table, &[b"stsd"])?;
    let mut entries = Boxes {
        data: list.get(8..).ok_or(Failure::Corrupt)?,
    };
    let (name, entry) = entries.next()?.ok_or(Failure::Corrupt)?;
    if kind == b"vide" {
        let (width, height) = (be(entry, 24, 2)? as u32, be(entry, 26, 2)? as u32);
        let codec = if matches!(&name, b"avc1" | b"avc3") {
            let config = Boxes::path(entry.get(78..).ok_or(Failure::Corrupt)?, &[b"avcC"])?;
            Codec::H264 {
                profile: be(config, 1, 1)? as u8,
                constraints: be(config, 2, 1)? as u8,
                level: be(config, 3, 1)? as u8,
            }
        } else {
            Codec::Other(name)
        };
        let (frames_per_second, variable) = rate(Boxes::path(table, &[b"stts"])?, scale)?;
        return Ok(Some(Stream {
            codec,
            shape: Shape::Video {
                width,
                height,
                frames_per_second,
                variable,
            },
        }));
    }
    let mut channels = be(entry, 16, 2)? as u16;
    let mut rate = (be(entry, 24, 4)? >> 16) as u32;
    let codec = if &name == b"mp4a" && be(entry, 8, 2)? == 0 {
        let config = Boxes::path(entry.get(28..).ok_or(Failure::Corrupt)?, &[b"esds"])?;
        let (codec, layout) = descriptor(config.get(4..).ok_or(Failure::Corrupt)?)?;
        if let Some((actual, count)) = layout {
            rate = actual;
            channels = count.unwrap_or(channels);
        }
        codec
    } else {
        Codec::Other(name)
    };
    Ok(Some(Stream {
        codec,
        shape: Shape::Audio { rate, channels },
    }))
}

fn rate(table: &[u8], scale: u64) -> Result<(Option<f64>, bool)> {
    let count = usize::try_from(be(table, 4, 4)?).map_err(|_| Failure::Corrupt)?;
    let rows = take(table, 8, count.checked_mul(8).ok_or(Failure::Corrupt)?)?;
    let (mut frames, mut length) = (0u64, 0u64);
    let mut deltas = Vec::new();
    for row in rows.as_chunks::<8>().0 {
        let (number, delta) = (be(row, 0, 4)?, be(row, 4, 4)?);
        frames += number;
        length = length.checked_add(number * delta).ok_or(Failure::Corrupt)?;
        // The last frame alone may be shorter in a constant stream.
        if number > 1 || deltas.is_empty() {
            deltas.push(delta);
        }
    }
    deltas.dedup();
    let average = (length != 0).then(|| frames as f64 * scale as f64 / length as f64);
    Ok((average, deltas.len() > 1))
}

/// ISO/IEC 14496-1 descriptors carry a size of up to four seven-bit groups.
fn section<'a>(data: &mut &'a [u8]) -> Result<(u8, &'a [u8])> {
    let tag = be(data, 0, 1)? as u8;
    let mut size = 0;
    let mut at = 1;
    loop {
        let byte = be(data, at, 1)? as usize;
        size = size << 7 | byte & 0x7f;
        at += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if at == 5 {
            return Err(Failure::Corrupt);
        }
    }
    let body = take(data, at, size)?;
    *data = &data[at + size..];
    Ok((tag, body))
}

type Layout = Option<(u32, Option<u16>)>;

fn descriptor(mut data: &[u8]) -> Result<(Codec, Layout)> {
    let (tag, stream) = section(&mut data)?;
    if tag != 3 {
        return Err(Failure::Corrupt);
    }
    let flags = be(stream, 2, 1)?;
    let mut skip = 3 + if flags & 0x80 != 0 { 2 } else { 0 };
    if flags & 0x40 != 0 {
        skip += 1 + be(stream, skip, 1)? as usize;
    }
    skip += if flags & 0x20 != 0 { 2 } else { 0 };
    let mut rest = stream.get(skip..).ok_or(Failure::Corrupt)?;
    let (tag, config) = section(&mut rest)?;
    if tag != 4 {
        return Err(Failure::Corrupt);
    }
    match be(config, 0, 1)? {
        0x40 => {}
        0x69 | 0x6b => return Ok((Codec::Mp3, None)),
        kind => return Ok((Codec::Other([b'm', b'4', b'a', kind as u8]), None)),
    }
    let mut rest = config.get(13..).ok_or(Failure::Corrupt)?;
    let (tag, setup) = section(&mut rest)?;
    if tag != 5 {
        return Err(Failure::Corrupt);
    }
    aac(setup)
}

/// ISO/IEC 14496-3 §1.6.2.1 AudioSpecificConfig.
fn aac(setup: &[u8]) -> Result<(Codec, Layout)> {
    let mut position = 0;
    let mut bits = |count: usize| {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = setup.get(position / 8).ok_or(Failure::Corrupt)?;
            value = value << 1 | u32::from(byte >> (7 - position % 8) & 1);
            position += 1;
        }
        Ok::<_, Failure>(value)
    };
    let mut object = bits(5)?;
    if object == 31 {
        object = 32 + bits(6)?;
    }
    const RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let index = bits(4)?;
    let rate = if index == 15 {
        bits(24)?
    } else {
        *RATES.get(index as usize).ok_or(Failure::Corrupt)?
    };
    let channels = match bits(4)? {
        0 => None,
        value @ 1..=6 => Some(value as u16),
        7 => Some(8),
        _ => return Err(Failure::Corrupt),
    };
    let object = object as u8;
    Ok((Codec::Aac { object }, Some((rate, channels))))
}

fn wav(data: &[u8]) -> Result<Format> {
    let mut at = 12;
    let mut stream = None;
    loop {
        let kind = take(data, at, 4)?;
        let size = usize::try_from(le(data, at + 4, 4)?).map_err(|_| Failure::Corrupt)?;
        let body = at + 8;
        if kind == b"fmt " {
            let format = take(data, body, size)?;
            let tag = match le(format, 0, 2)? {
                0xfffe => le(format, 24, 2)?,
                tag => tag,
            };
            let bits = le(format, 14, 2)? as u16;
            let codec = if tag == 1 {
                Codec::Pcm { bits }
            } else {
                Codec::Other([b'w', b'v', (tag >> 8) as u8, tag as u8])
            };
            let shape = Shape::Audio {
                channels: le(format, 2, 2)? as u16,
                rate: le(format, 4, 4)? as u32,
            };
            stream = Some((Stream { codec, shape }, le(format, 8, 4)?));
        } else if kind == b"data" {
            let (stream, speed) = stream.ok_or(Failure::Corrupt)?;
            take(data, body, size)?;
            return Ok(Format {
                container: Container::Wav,
                duration_ms: Some(milliseconds(size as u64, speed)?),
                streams: vec![stream],
            });
        }
        at = body
            .checked_add(size)
            .and_then(|next| next.checked_add(size % 2))
            .ok_or(Failure::Corrupt)?;
    }
}

struct Frame {
    size: usize,
    samples: u64,
    rate: u32,
    channels: u16,
}

/// ISO/IEC 11172-3 and 13818-3 Layer III frame headers, with the 2.5 rate extension.
fn frame(head: &[u8]) -> Option<Frame> {
    if head[0] != 0xff || head[1] & 0xe0 != 0xe0 || head[1] >> 1 & 3 != 1 {
        return None;
    }
    let version = head[1] >> 3 & 3;
    const FIRST: [usize; 14] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const SECOND: [usize; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let index = usize::from(head[2] >> 4).checked_sub(1)?;
    let (table, divisor, samples) = match version {
        3 => (FIRST, 1, 1152),
        2 => (SECOND, 2, 576),
        0 => (SECOND, 4, 576),
        _ => return None,
    };
    let base = *[44_100, 48_000, 32_000].get(usize::from(head[2] >> 2 & 3))?;
    let rate = base / divisor;
    let padding = usize::from(head[2] >> 1 & 1);
    Some(Frame {
        size: samples / 8 * table.get(index)? * 1000 / rate as usize + padding,
        samples: samples as u64,
        rate,
        channels: if head[3] >> 6 == 3 { 1 } else { 2 },
    })
}

fn mp3(data: &[u8]) -> Result<Format> {
    let mut at = 0;
    if data.starts_with(b"ID3") {
        let size = take(data, 6, 4)?
            .iter()
            .fold(0, |value, &byte| value << 7 | usize::from(byte & 0x7f));
        let footer = if data[5] & 0x10 != 0 { 10 } else { 0 };
        at = 10 + size + footer;
    }
    let first = frame(take(data, at, 4)?).ok_or(Failure::Corrupt)?;
    let mut samples = 0;
    while let Some(rest) = data.get(at..).filter(|rest| !rest.is_empty()) {
        if rest.iter().all(|byte| *byte == 0) {
            break;
        }
        if [b"TAG".as_slice(), b"APETAGEX", b"LYRICS"]
            .iter()
            .any(|tag| rest.starts_with(tag))
        {
            break;
        }
        let Some(next) = rest.get(..4).and_then(frame) else {
            return Err(Failure::Corrupt);
        };
        // An information frame carries stream totals instead of sound.
        let side = [b"Xing", b"Info"]
            .iter()
            .any(|tag| samples == 0 && rest[..rest.len().min(48)].windows(4).any(|w| w == *tag));
        if !side {
            samples += next.samples;
        }
        if next.size > rest.len() {
            return Err(Failure::Corrupt);
        }
        at += next.size;
    }
    Ok(Format {
        container: Container::Mp3,
        duration_ms: Some(milliseconds(samples, first.rate.into())?),
        streams: vec![Stream {
            codec: Codec::Mp3,
            shape: Shape::Audio {
                rate: first.rate,
                channels: first.channels,
            },
        }],
    })
}
