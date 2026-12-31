use eoc_show::media::Failure;
use eoc_show::media::format::{Codec, Container, Shape, Stream, inspect};

const MP4: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");

fn wav(tag: u16, bits: u16) -> Vec<u8> {
    let block = 2 * bits / 8;
    let mut data = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
    data.extend(tag.to_le_bytes());
    data.extend(2u16.to_le_bytes());
    data.extend(48_000u32.to_le_bytes());
    data.extend((48_000 * u32::from(block)).to_le_bytes());
    data.extend(block.to_le_bytes());
    data.extend(bits.to_le_bytes());
    data.extend(b"LIST\x03\0\0\0abc\0data");
    let size = 4800 * u32::from(block);
    data.extend(size.to_le_bytes());
    data.resize(data.len() + size as usize, 0);
    data
}

fn mp3(frames: usize) -> Vec<u8> {
    let mut data = b"ID3\x04\0\0\0\0\0\x05\0\0\0\0\0".to_vec();
    for _ in 0..frames {
        // MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, mono.
        let at = data.len();
        data.extend([0xff, 0xfb, 0x90, 0xc0]);
        data.resize(at + 417, 0);
    }
    data.extend(b"TAG");
    data.resize(data.len() + 125, 0);
    data
}

#[test]
fn the_fixture_reports_its_codecs_size_rate_and_length() {
    let format = inspect(MP4).unwrap().unwrap();
    assert_eq!(format.container, Container::Mp4);
    assert!(format.required());
    assert!((1990..=2060).contains(&format.duration_ms.unwrap()));
    assert!(format.streams.iter().any(|s| matches!(
        s,
        Stream {
            codec: Codec::H264 { .. },
            shape: Shape::Video { width: 1.., height: 1.., frames_per_second: Some(rate), .. }
        } if *rate > 1.
    )));
    assert!(format.streams.iter().any(|s| matches!(
        s,
        Stream {
            codec: Codec::Aac { .. },
            shape: Shape::Audio {
                rate: 8000..,
                channels: 1..=2
            }
        }
    )));
}

#[test]
fn pcm_and_mp3_lengths_come_from_the_samples() {
    let pcm = inspect(&wav(1, 16)).unwrap().unwrap();
    assert_eq!(
        (pcm.container, pcm.duration_ms),
        (Container::Wav, Some(100))
    );
    assert_eq!(
        pcm.streams,
        [Stream {
            codec: Codec::Pcm { bits: 16 },
            shape: Shape::Audio {
                rate: 48_000,
                channels: 2
            }
        }]
    );
    assert!(pcm.required());
    assert!(!inspect(&wav(3, 32)).unwrap().unwrap().required());
    let song = inspect(&mp3(100)).unwrap().unwrap();
    assert_eq!(song.duration_ms, Some(100 * 1152 * 1000 / 44_100));
    assert!(song.required());
    assert_eq!(
        song.streams[0].shape,
        Shape::Audio {
            rate: 44_100,
            channels: 1
        }
    );
}

#[test]
fn damaged_required_files_are_corrupt_and_unknown_containers_are_left_to_the_host() {
    assert_eq!(inspect(b"OggS\0\0\0\0\0\0\0\0"), Ok(None));
    assert_eq!(inspect(&[]), Ok(None));
    let song = mp3(3);
    let sound = wav(1, 16);
    for data in [
        &MP4[..MP4.len() / 2],
        &song[..700],
        &sound[..200],
        &MP4[..12],
    ] {
        assert_eq!(inspect(data), Err(Failure::Corrupt));
    }
    for end in 0..MP4.len().min(4096) {
        let _ = inspect(&MP4[..end]);
    }
    for at in 0..MP4.len() {
        let mut data = MP4.to_vec();
        data[at] ^= 0xff;
        let _ = inspect(&data);
    }
}
