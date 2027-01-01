use std::io::{Cursor, Read};

use zip::ZipArchive;

use super::{Parts, tail, validate_entry};
use crate::{Error, MAX_PACKAGE_BYTES, Result, stream};

pub(super) fn verify(parts: &Parts, bytes: &[u8]) -> Result<()> {
    stream::verify()?;
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(Error::Limit);
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    if zip.len() > usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    zip.validate_header_consistency()?;
    if zip.len() != parts.entries().len() || zip.comment() != parts.comment() {
        return Err(Error::InvalidPackage);
    }
    tail::check_bytes(bytes, zip.comment(), zip.central_directory_start())
        .map_err(|_| Error::InvalidPackage)?;

    // Header validation and equal counts make the name comparison order-independent.
    let mut remaining = MAX_PACKAGE_BYTES;
    let mut buffer = [0u8; stream::BLOCK];
    for index in 0..zip.len() {
        let mut file = zip.by_index(index)?;
        let name = validate_entry(&file)?;
        let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
        remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
        let expected = parts.stored_bytes(name)?;
        if size != expected.len() {
            return Err(Error::InvalidPackage);
        }
        for chunk in expected.chunks(buffer.len()) {
            let read = &mut buffer[..chunk.len()];
            file.read_exact(read)?;
            if read != chunk {
                return Err(Error::InvalidPackage);
            }
            stream::verify()?;
        }
        // The ZIP reader validates the CRC on a nonempty read at EOF, even for directories.
        if file.read(&mut buffer[..1])? != 0 {
            return Err(Error::InvalidPackage);
        }
        if expected.is_empty() {
            stream::verify()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{ErrorKind, Write};

    use zip::CompressionMethod::{Deflated, Stored};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use eoc_model::quota::{self, Exceeded, Limits, Quota};

    use super::super::MAX_RATIO;
    use super::*;
    use crate::MAX_EXPANDED_BYTES;

    fn package(
        entries: &[(&str, &[u8])],
        method: CompressionMethod,
        comment: &[u8],
    ) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(method);
        for &(name, data) in entries {
            if name.ends_with('/') {
                zip.add_directory(name, options)?;
            } else {
                zip.start_file(name, options)?;
                zip.write_all(data)?;
            }
        }
        zip.set_raw_comment(comment.into())?;
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn compare_by_name_across_reordering_recompression_and_xml_edits() -> Result<()> {
        let comment = b"\xff\0PK\x05\x06";
        let video = include_bytes!("../../../../tests/fixtures/sync.mp4");
        let mut entries: [(&str, &[u8]); 6] = [
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.presentation",
            ),
            ("Media/movie.mp4", video),
            ("Media/", b""),
            ("Media/sound.wav", b"RIFF\0\xff"),
            ("Pictures/封面.png", b"\x89PNG\r\n\x1a\n"),
            ("content.xml", b"<a/>"),
        ];
        let mut parts = Parts::read(&package(&entries, Stored, comment)?)?;
        parts.set("content.xml", "<b/>".into())?;
        entries[5].1 = b"<b/>";
        entries[1..].reverse();
        verify(&parts, &package(&entries, Stored, comment)?)?;
        verify(&parts, &parts.encode()?)?;
        assert_eq!(
            verify(&parts, &package(&entries, Deflated, comment)?),
            Err(Error::InvalidPackage)
        );
        entries.swap(0, 1);
        assert_eq!(
            verify(&parts, &package(&entries, Stored, comment)?),
            Err(Error::InvalidPackage)
        );
        Ok(())
    }

    #[test]
    fn unchanged_stored_media_is_written_as_it_was_and_everything_else_is_compressed() -> Result<()>
    {
        let media = [7; 4096];
        let xml = "<a/>".repeat(1024);
        let source = package(
            &[
                ("content.xml", xml.as_bytes()),
                ("kept.mp4", &media),
                ("changed.mp4", &media),
            ],
            Stored,
            b"",
        )?;
        let mut parts = Parts::read(&source)?;
        parts.set_bytes("changed.mp4", vec![8; 4096])?;
        parts.add_bytes("added.mp4", vec![9; 4096])?;
        let saved = parts.encode()?;
        let mut zip = ZipArchive::new(Cursor::new(&saved))?;
        let mut stored = Vec::new();
        for index in 0..zip.len() {
            let file = zip.by_index(index)?;
            if file.compression() == Stored {
                stored.push(validate_entry(&file)?.to_owned());
            } else {
                assert!(file.compressed_size() < file.size() / 8);
            }
        }
        assert_eq!(stored, ["kept.mp4"]);
        let again = Parts::read(&saved)?;
        assert_eq!(again.bytes("kept.mp4")?, media);
        assert_eq!(again.bytes("changed.mp4")?, [8; 4096]);
        Ok(())
    }

    #[test]
    fn reject_same_length_media_or_xml_rewritten_with_a_valid_crc() -> Result<()> {
        let mut video = vec![0xff; 128 * 1024 + 1];
        let original = package(&[("video.mp4", &video), ("a.xml", b"<a/>")], Stored, b"")?;
        let parts = Parts::read(&original)?;
        let changed_xml = package(&[("video.mp4", &video), ("a.xml", b"<b/>")], Deflated, b"")?;
        assert_eq!(verify(&parts, &changed_xml), Err(Error::InvalidPackage));
        *video.last_mut().unwrap() ^= 1;
        let changed_video = package(&[("video.mp4", &video), ("a.xml", b"<a/>")], Deflated, b"")?;
        assert_eq!(verify(&parts, &changed_video), Err(Error::InvalidPackage));
        Ok(())
    }

    #[test]
    fn reject_missing_extra_renamed_resized_parts_and_changed_raw_comment() -> Result<()> {
        let entries: [(&str, &[u8]); 1] = [("doc.bin", b"\0\xff")];
        let comment = b"\xff\0";
        let mut trailing = package(&entries, Stored, comment)?;
        let parts = Parts::read(&trailing)?;
        trailing.extend_from_slice(comment);
        for wrong in [
            package(&[], Stored, comment)?,
            package(&[entries[0], ("extra", b"")], Stored, comment)?,
            package(&[("Doc.bin", entries[0].1)], Stored, comment)?,
            package(&[("doc.bin", b"\0")], Stored, comment)?,
            package(&entries, Stored, b"\xfe\0")?,
            trailing,
        ] {
            assert_eq!(verify(&parts, &wrong), Err(Error::InvalidPackage));
        }
        Ok(())
    }

    #[test]
    fn reject_duplicates_even_when_the_visible_names_and_contents_match() -> Result<()> {
        let parts = Parts::read(&package(&[("a", b"same")], Stored, b"")?)?;
        let mut bytes = package(&[("a", b"same"), ("b", b"same")], Stored, b"")?;
        let (local, central) = {
            let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
            let second = zip.by_index_raw(1)?;
            (second.header_start(), second.central_header_start())
        };
        bytes[local as usize + 30] = b'a';
        bytes[central as usize + 46] = b'a';
        assert_eq!(verify(&parts, &bytes), Err(Error::InvalidPackage));
        Ok(())
    }

    #[test]
    fn reject_damaged_local_header_and_invalid_deflate_stream() -> Result<()> {
        let mut bytes = package(&[("part", b"payload")], Deflated, b"")?;
        let parts = Parts::read(&bytes)?;
        let start = ZipArchive::new(Cursor::new(&bytes))?
            .by_index(0)?
            .data_start()
            .unwrap() as usize;
        bytes[30] ^= 1; // First byte of the local file name.
        assert_eq!(verify(&parts, &bytes), Err(Error::InvalidPackage));
        bytes[30] ^= 1;
        bytes[start] |= 0b110; // Reserved DEFLATE block type.
        assert!(matches!(verify(&parts, &bytes), Err(Error::Io(_))));
        Ok(())
    }

    #[test]
    fn require_exact_stream_length_and_limit_declared_sizes_before_reading() -> Result<()> {
        let parts = Parts::read(&package(&[("part", b"abc")], Stored, b"")?)?;
        for (data, declared, error) in [
            (b"ab".as_slice(), 3u32, Error::Io(ErrorKind::UnexpectedEof)),
            (b"abcd", 3, Error::Io(ErrorKind::InvalidData)),
            (b"abc", MAX_PACKAGE_BYTES as u32 + 1, Error::Limit),
        ] {
            let mut bytes = package(&[("part", data)], Deflated, b"")?;
            let central = ZipArchive::new(Cursor::new(&bytes))?.central_directory_start() as usize;
            // Give both headers the same incorrect uncompressed size.
            bytes[22..26].copy_from_slice(&declared.to_le_bytes());
            bytes[central + 24..central + 28].copy_from_slice(&declared.to_le_bytes());
            assert_eq!(verify(&parts, &bytes), Err(error));
        }
        Ok(())
    }

    #[test]
    fn a_small_package_cannot_claim_the_whole_expanded_size() -> Result<()> {
        let open = |payload: usize, declared: usize| {
            let mut bytes = package(&[("part", &vec![7; payload])], Stored, b"")?;
            let central = ZipArchive::new(Cursor::new(&bytes))?.central_directory_start() as usize;
            let size = (declared as u32).to_le_bytes();
            bytes[8..10].copy_from_slice(&8u16.to_le_bytes());
            bytes[central + 10..central + 12].copy_from_slice(&8u16.to_le_bytes());
            bytes[22..26].copy_from_slice(&size);
            bytes[central + 24..central + 28].copy_from_slice(&size);
            let stored = bytes.len();
            let (result, report) = quota::measure(Limits::default(), || 0, || Parts::read(&bytes));
            Ok::<_, Error>((stored, result.map(|_| ()), report.exceeded))
        };
        for declared in [MAX_EXPANDED_BYTES - 1, MAX_EXPANDED_BYTES] {
            assert_eq!(open(3, declared)?.1, Ok(()));
        }
        let (_, result, exceeded) = open(3, MAX_EXPANDED_BYTES + 1)?;
        assert_eq!(result, Err(Error::Limit));
        let refusal = Exceeded {
            quota: Quota::ExpandedBytes,
            limit: MAX_EXPANDED_BYTES as u64,
            requested: MAX_EXPANDED_BYTES as u64 + 1,
        };
        assert_eq!(exceeded, Some(refusal));
        let payload = 5 << 20;
        let stored = open(payload, payload)?.0;
        for (declared, accepted) in [(-1isize, true), (0, true), (1, false)] {
            let declared = (stored * MAX_RATIO).strict_add_signed(declared);
            assert_eq!(open(payload, declared)?.1.is_ok(), accepted);
        }
        let payload = MAX_PACKAGE_BYTES / MAX_RATIO + 1;
        for (declared, accepted) in [
            (MAX_PACKAGE_BYTES - 1, true),
            (MAX_PACKAGE_BYTES, true),
            (MAX_PACKAGE_BYTES + 1, false),
        ] {
            assert_eq!(open(payload, declared)?.1.is_ok(), accepted);
        }
        Ok(())
    }

    #[test]
    fn read_through_eof_to_check_crc_including_empty_entries() -> Result<()> {
        for entry in [("dir/", b"".as_slice()), ("file", b"payload")] {
            let mut bytes = package(&[entry], Stored, b"")?;
            let parts = Parts::read(&bytes)?;
            let central = ZipArchive::new(Cursor::new(&bytes))?.central_directory_start() as usize;
            // Keep both headers consistent and leave the payload intact.
            bytes[14] ^= 1;
            bytes[central + 16] ^= 1;
            assert_eq!(
                verify(&parts, &bytes),
                Err(Error::Io(ErrorKind::InvalidData))
            );
        }
        Ok(())
    }
}
