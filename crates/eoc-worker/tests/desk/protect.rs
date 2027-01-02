//! Protected sections of an ODT text document, opened and closed through the desk.
use super::*;

fn odt(body: &str) -> Vec<u8> {
    let mime = "application/vnd.oasis.opendocument.text";
    let parts = [
        ("mimetype", mime.to_owned()),
        (
            "META-INF/manifest.xml",
            format!(
                r#"<m:manifest xmlns:m="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" m:version="1.4"><m:file-entry m:full-path="/" m:version="1.4" m:media-type="{mime}"/><m:file-entry m:full-path="content.xml" m:media-type="text/xml"/></m:manifest>"#
            ),
        ),
        (
            "content.xml",
            format!(
                r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.4"><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
            ),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file(name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_protected_section_opens_for_edits_and_closes_again() {
    let body = r#"<text:p>free</text:p><text:section text:name="A" text:protected="true"><text:p>closed</text:p></text:section>"#;
    let bytes = odt(body);
    both(|trace| {
        trace.open(&bytes)?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let write = |text: &str| Operation::ReplaceText {
            target: ids[1].into_target(),
            bytes: 0..6,
            text: text.to_owned(),
        };
        let protect = |object, protect| Operation::ProtectPart { object, protect };
        let refused = trace.edit(Command::Transaction(vec![write("opened")]));
        assert_eq!(refused.unwrap_err().code, ErrorCode::ReadOnly);
        // One step lifts the protection and edits what it closed.
        trace.edit(Command::Transaction(vec![
            protect(ids[1], false),
            write("opened"),
        ]))?;
        assert_eq!(trace.text(ids[1].into_target())?, "opened");
        trace.edit(Command::Transaction(vec![protect(ids[1], true)]))?;
        let refused = trace.edit(Command::Transaction(vec![write("closed")]));
        assert_eq!(refused.unwrap_err().code, ErrorCode::ReadOnly);
        let outside = trace.edit(Command::Transaction(vec![protect(ids[0], true)]));
        assert_eq!(outside.unwrap_err().subject.step, Some(0));
        trace.edit(Command::Undo)?;
        trace.edit(Command::Undo)?;
        assert_eq!(trace.text(ids[1].into_target())?, "closed");
        Ok(())
    });
}
