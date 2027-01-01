use std::sync::OnceLock;

use eoc::model::{
    AnimationEffect, Document, Drawing, Model, Shape, SlideAnimation, SlideSize, SlideTransition,
    Snapshot, TransitionEffect,
};
use eoc::show::media::format::{Codec, Container, Format, Shape as Layout, Stream, inspect};
use eoc::show::session::{Checkpoint, Command, Mode, Show, Start, Targets};

use super::rng::{Rng, digest};
use super::run::Case;
use super::targets::Verdict;

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = body.len() as u32 + 8;
    [&size.to_be_bytes(), &kind[..], body].concat()
}

fn times(rng: &mut Rng, scale: u32, length: u32) -> Vec<u8> {
    let [scale, short] = [scale, length].map(u32::to_be_bytes);
    if rng.one_in(2) {
        return [&[0; 12][..], &scale, &short].concat();
    }
    [&[1][..], &[0; 19], &scale, &u64::from(length).to_be_bytes()].concat()
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    [&[tag, body.len() as u8], body].concat()
}

fn movie(rng: &mut Rng) -> (Vec<u8>, Format) {
    let mut streams = Vec::new();
    let length = rng.below(90_000) as u32;
    let mut body = atom(b"mvhd", &times(rng, 600, length));
    for _ in 0..rng.below(4) {
        let (kind, entry, frames, stream) = if rng.one_in(2) {
            let [width, height] = [(); 2].map(|_| rng.below(4000) as u16);
            let [profile, constraints, level] = [(); 3].map(|_| rng.next() as u8);
            let mut entry = vec![0; 78];
            entry[24..26].copy_from_slice(&width.to_be_bytes());
            entry[26..28].copy_from_slice(&height.to_be_bytes());
            entry.extend(atom(b"avcC", &[1, profile, constraints, level]));
            let frames = 1 + rng.below(500) as u32;
            let shape = Layout::Video {
                width: width.into(),
                height: height.into(),
                frames_per_second: Some(f64::from(frames) * 30_000.0 / f64::from(frames * 1000)),
                variable: false,
            };
            let codec = Codec::H264 {
                profile,
                constraints,
                level,
            };
            (
                b"vide",
                atom(b"avc1", &entry),
                frames,
                Stream { codec, shape },
            )
        } else {
            let setup = (2u16 << 11 | 3 << 7 | 2 << 3).to_be_bytes();
            let config = [&[0x40][..], &[0; 12], &descriptor(5, &setup)].concat();
            let track = descriptor(3, &[&[0; 3][..], &descriptor(4, &config)].concat());
            let mut entry = vec![0; 28];
            entry.extend(atom(b"esds", &[&[0; 4][..], &track].concat()));
            let shape = Layout::Audio {
                rate: 48_000,
                channels: 2,
            };
            let codec = Codec::Aac { object: 2 };
            (b"soun", atom(b"mp4a", &entry), 1, Stream { codec, shape })
        };
        let table = [
            atom(b"stsd", &[&[0; 8][..], &entry].concat()),
            atom(
                b"stts",
                &[[0, 1, frames, 1000].map(u32::to_be_bytes).concat()].concat(),
            ),
        ]
        .concat();
        let media = [
            atom(b"mdhd", &times(rng, 30_000, 0)),
            atom(b"hdlr", &[&[0; 8][..], kind].concat()),
            atom(b"minf", &atom(b"stbl", &table)),
        ]
        .concat();
        body.extend(atom(b"trak", &atom(b"mdia", &media)));
        streams.push(stream);
    }
    let format = Format {
        container: Container::Mp4,
        duration_ms: (length != 0).then(|| u64::from(length) * 1000 / 600),
        streams,
    };
    (
        [atom(b"ftyp", b"isom"), atom(b"moov", &body)].concat(),
        format,
    )
}

fn wave(rng: &mut Rng) -> (Vec<u8>, Format) {
    let (channels, bits) = (1 + rng.below(8) as u16, 8 * (1 + rng.below(4) as u16));
    let rate = 1 + rng.below(192_000) as u32;
    let speed = rate * u32::from(channels) * u32::from(bits) / 8;
    let size = rng.below(200);
    let mut head = vec![1, 0];
    head.extend(channels.to_le_bytes());
    head.extend(rate.to_le_bytes());
    head.extend(speed.to_le_bytes());
    head.extend((channels * bits / 8).to_le_bytes());
    head.extend(bits.to_le_bytes());
    let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
    if rng.one_in(3) {
        out.extend(b"LIST\x03\0\0\0abc\0");
    }
    out.extend(b"fmt \x10\0\0\0");
    out.extend(head);
    out.extend(b"data");
    out.extend((size as u32).to_le_bytes());
    out.extend(rng.bytes(size));
    let format = Format {
        container: Container::Wav,
        duration_ms: Some(size as u64 * 1000 / u64::from(speed)),
        streams: vec![Stream {
            codec: Codec::Pcm { bits },
            shape: Layout::Audio { rate, channels },
        }],
    };
    (out, format)
}

fn layer(rng: &mut Rng) -> (Vec<u8>, Format) {
    let mut out = Vec::new();
    if rng.one_in(2) {
        let size = rng.below(120);
        out.extend(b"ID3\x04\0\0\0\0\0");
        out.push(size as u8);
        out.extend(rng.bytes(size));
    }
    let mono = rng.one_in(2);
    let count = 1 + rng.below(4);
    for _ in 0..count {
        // MPEG 1, 128 kbit/s and 44,100 Hz: 144 * 128,000 / 44,100 bytes.
        let start = out.len();
        out.extend([0xff, 0xfb, 0x90, if mono { 0xc0 } else { 0 }]);
        out.resize(start + 417, 0x55);
    }
    let format = Format {
        container: Container::Mp3,
        duration_ms: Some(count as u64 * 1152 * 1000 / 44_100),
        streams: vec![Stream {
            codec: Codec::Mp3,
            shape: Layout::Audio {
                rate: 44_100,
                channels: if mono { 1 } else { 2 },
            },
        }],
    };
    (out, format)
}

pub fn clip(rng: &mut Rng) -> Case {
    let (bytes, format) = [movie, wave, layer][rng.below(3)](rng);
    Case::valid(bytes, vec![format!("{format:?}")])
}

pub fn container(case: &Case) -> Verdict {
    let found = inspect(&case.bytes).map_err(|error| format!("{error:?}"));
    if case.valid {
        assert_eq!(
            found
                .as_ref()
                .map(|format| format!("{:?}", format.as_ref().unwrap())),
            Ok(case.expect[0].clone())
        );
    }
    if let Some(format) = found.as_ref().ok().and_then(Option::as_ref) {
        assert!(format.required() <= !format.streams.is_empty());
    }
    found.map(|format| digest(format!("{format:?}").as_bytes()))
}

fn deck() -> &'static Snapshot {
    static DECK: OnceLock<Snapshot> = OnceLock::new();
    DECK.get_or_init(|| {
        let mut model = Model::default();
        let pages = [(); 3].map(|_| model.begin_slide().unwrap());
        model
            .set_slide_size(SlideSize {
                width_emu: 9_144_000,
                height_emu: 6_858_000,
            })
            .unwrap();
        for page in pages {
            let [first, second] = [(); 2].map(|_| {
                let shape = Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 640_000,
                    height_emu: 360_000,
                    shape: Shape::Rectangle,
                };
                model.insert_on_slide(page, shape).unwrap()
            });
            let steps = vec![
                SlideAnimation::new(first, AnimationEffect::FadeIn),
                SlideAnimation::new(second, AnimationEffect::FadeOut),
            ];
            model.set_slide_animations(page, steps).unwrap();
        }
        let turn = SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(500),
            advance_after_ms: Some(400),
            ..Default::default()
        };
        model.record_slide_transition(pages[2], turn).unwrap();
        Document::new(model).unwrap().snapshot().unwrap()
    })
}

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

fn play(show: &mut Show, step: usize, at: u64) {
    let command = [
        Command::Advance,
        Command::NextPage,
        Command::Tick,
        Command::PreviousStep,
        Command::PreviousPage,
        Command::Pause,
        Command::Bind(SCREENS),
        Command::Resume,
        Command::Black(true),
        Command::Black(false),
        Command::ResetTimer,
    ][step];
    // A paused show and one without a timer refuse some of these.
    let _ = show.command(command, at);
}

pub fn record(rng: &mut Rng) -> Case {
    let mut show = Show::new(deck(), Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap();
    let mut at = 0;
    for _ in 0..rng.below(12) {
        at += rng.below(700) as u64;
        play(&mut show, rng.below(11), at);
    }
    Case::valid(show.checkpoint(&[]).unwrap().encode(), vec![])
}

fn resume(bytes: &[u8], valid: bool) -> Verdict {
    let record = match Checkpoint::decode(bytes) {
        Ok(record) => record,
        Err(error) => {
            assert!(!valid, "{error:?}");
            return Err(format!("{error:?}"));
        }
    };
    assert_eq!(record.encode(), bytes, "a record has two spellings");
    let mut show = match Show::restore(deck(), &record, 0) {
        Ok(restored) => restored.show,
        Err(error) => {
            assert!(!valid, "{error:?}");
            return Err(format!("{error:?}"));
        }
    };
    let place = format!("{:?} {:?}", show.status(), show.current());
    for (at, step) in (0..11).chain([1, 1, 4, 0]).enumerate() {
        play(&mut show, step, at as u64 * 300);
        if let Ok(record) = show.checkpoint(&[]) {
            assert_eq!(Checkpoint::decode(&record.encode()).as_ref(), Ok(&record));
        }
    }
    Ok(digest(place.as_bytes()))
}

pub fn checkpoint(case: &Case) -> Verdict {
    let found = resume(&case.bytes, case.valid);
    // A correct sum lets a damaged record reach the checks behind it.
    let mut forged = case.bytes.clone();
    if let Some(end) = forged.len().checked_sub(8) {
        let sum = digest(&forged[..end]).to_le_bytes();
        forged[end..].copy_from_slice(&sum);
        if forged != case.bytes {
            return resume(&forged, false);
        }
    }
    found
}
