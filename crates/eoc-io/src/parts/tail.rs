use super::Archive;
use crate::{Error, Result};

const EOCD_SIZE: usize = 22;

pub(super) fn check(archive: &Archive) -> Result<()> {
    // Anchor at EOF because binary comments may contain other end signatures.
    let bytes = archive.clone().into_inner().into_inner();
    check_bytes(&bytes, archive.comment(), archive.central_directory_start())
}

pub(crate) fn check_bytes(bytes: &[u8], comment: &[u8], directory_start: u64) -> Result<()> {
    let (before, end) = bytes
        .strip_suffix(comment)
        .and_then(|prefix| prefix.split_last_chunk::<EOCD_SIZE>())
        .ok_or(Error::InvalidShowComment)?;
    let declared = u16::from_le_bytes([end[20], end[21]]);
    if !end.starts_with(b"PK\x05\x06") || usize::from(declared) != comment.len() {
        return Err(Error::InvalidShowComment);
    }

    // Only ZIP64 inserts another end record and locator after the directory.
    let size = u32::from_le_bytes([end[12], end[13], end[14], end[15]]);
    let directory_end = directory_start.checked_add(u64::from(size));
    let zip64 = before
        .last_chunk::<20>()
        .is_some_and(|locator| locator.starts_with(b"PK\x06\x07"));
    if directory_end != Some(before.len() as u64) && !zip64 {
        return Err(Error::InvalidShowComment);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn package(comment: &[u8]) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("part", SimpleFileOptions::default())?;
        zip.set_raw_comment(comment.into())?;
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn binary_comments_can_contain_end_signatures() -> Result<()> {
        let mut full = vec![0xff; usize::from(u16::MAX)];
        full[1..5].copy_from_slice(b"PK\x05\x06");
        full[21..23].fill(0);
        for comment in [b"".as_slice(), b"\xff\0PK\x05\x06", &full] {
            let archive = Archive::new(Cursor::new(package(comment)?.into()))?;
            assert_eq!(archive.comment(), comment);
            check(&archive)?;
        }
        Ok(())
    }

    #[test]
    fn reject_data_omitted_by_the_declared_length() -> Result<()> {
        let show = b"ElyShow\n{\"version\":1,\"slides\":[]}";
        for comment in [b"".as_slice(), show, b"\xff\0"] {
            let mut bytes = package(comment)?;
            bytes.extend_from_slice(b"ElyShow\n\xff\0");
            let archive = Archive::new(Cursor::new(bytes.into()))?;
            assert_eq!(archive.comment(), comment);
            assert_eq!(check(&archive), Err(Error::InvalidShowComment));
        }
        Ok(())
    }

    #[test]
    fn reject_a_second_end_record_masking_the_comment() -> Result<()> {
        let comment = b"\xff\0";
        let mut bytes = package(comment)?;
        let start = bytes.len() - comment.len() - EOCD_SIZE;
        bytes.extend_from_within(start..start + EOCD_SIZE - 2);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        let archive = Archive::new(Cursor::new(bytes.into()))?;
        assert!(archive.comment().is_empty());
        assert_eq!(check(&archive), Err(Error::InvalidShowComment));
        Ok(())
    }

    #[test]
    fn zip64_uses_the_same_comment_boundary() -> Result<()> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("part", SimpleFileOptions::default())?;
        zip.set_raw_zip64_extensible_data_sector(vec![0; 8].into());
        zip.set_raw_comment(b"\xff\0".as_slice().into())?;
        let archive = Archive::new(Cursor::new(zip.finish()?.into_inner().into()))?;
        assert_eq!(archive.comment(), b"\xff\0");
        check(&archive)
    }
}
