//! Acceptance flow A12: one protected letter with a missing font, a dead link, unknown content and macros.

use std::io::ErrorKind;
use std::net::TcpListener;

use eoc::doc::{PrintOptions, paginate};
use eoc::text::Fonts;

use super::clean::{DOCM, MAN, project};
use super::encrypted_session::{OTHER, PASSWORD, encrypt, profile};
use super::*;

const DOCX: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const PAGE: &str = "entry/body.xml";
const OPAQUE: &str = "aux/unknown.dat";
const DATA: &[u8] = b"\x00\xfe\xffunknown 746186001\x0a\x0d\x1a";
const FONT: &str = "EOC-Missing";

/// The letter. Its field points at a port of this machine, so a request would be seen.
fn letter(mime: &str, address: &str, unknown: bool) -> Result<Vec<u8>> {
    let base = openxml(Doc, Transitional, mime)?;
    let field = format!(
        r#"<d:p><d:r><d:rPr><d:rFonts d:ascii="{FONT}" d:hAnsi="{FONT}"/></d:rPr><d:t>Declared</d:t></d:r></d:p>
        <d:p><d:fldSimple d:instr="INCLUDETEXT &quot;{address}&quot;"><d:r><d:t>cached</d:t></d:r></d:fldSimple></d:p><d:sectPr/>"#
    );
    let page = part(&base, PAGE)?.replace("<d:sectPr/>", &field);
    let types = part(&base, MAN)?.replace(
        "</m:Types>",
        &format!(
            r#"<m:Override PartName="/{OPAQUE}" ContentType="application/x-eoc-unknown"/></m:Types>"#
        ),
    );
    let mut changes = vec![(PAGE, page.as_bytes())];
    if unknown {
        changes.extend([(MAN, types.as_bytes()), (OPAQUE, DATA)]);
    }
    with_parts(&base, &changes)
}

/// Paragraph number, requested family and byte range of every font gap.
type Gap = (usize, Option<String>, std::ops::Range<usize>);

fn gaps(snapshot: &Snapshot) -> Vec<Gap> {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    let order = snapshot.model().order();
    paginate(snapshot, &mut fonts, &PrintOptions::default())
        .unwrap()
        .iter()
        .flat_map(|page| &page.lines)
        .flat_map(|line| {
            let at = order.iter().position(|&id| id == line.object).unwrap();
            line.issues
                .iter()
                .map(move |gap| (at, gap.requested.clone(), gap.bytes.clone()))
        })
        .collect()
}

/// A protected file starts as a compound file, and none of the letter can be read from it.
fn check_closed(bytes: &[u8]) {
    assert!(bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]));
    for word in [
        "Declared",
        "cached",
        ORIGINAL,
        FONT,
        "746186001",
        "vbaProject",
    ] {
        let wide: Vec<u8> = word.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for form in [word.as_bytes(), &wide] {
            assert!(!bytes.windows(form.len()).any(|w| w == form), "{word}");
        }
    }
}

#[test]
fn a12_open_and_save_under_every_condition_stay_offline_protected_and_locatable() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = format!("http://{}/part.docx", listener.local_addr()?);
    let format = Docx(Transitional);

    // Without macros the letter is edited and saved. Everything unknown comes back unchanged.
    let plain = letter(DOCX, &address, true)?;
    let bytes = encrypt(&plain, format, PASSWORD);
    let saved = with_file(&bytes, |file| {
        let mut session = Session::default();
        for (credential, expected) in [
            (None, Error::CredentialRequired),
            (Some(OTHER.as_bytes()), Error::InvalidCredential),
        ] {
            assert_eq!(session.open(Source { file, credential }), Err(expected));
        }
        let id = session.open(Source {
            file,
            credential: Some(PASSWORD.as_bytes()),
        })?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let links = session.external_links(&start)?;
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].source, links[0].part), (address.as_str(), PAGE));
        assert_eq!(links[0].cache, Some(b"cached".as_slice()));
        let found = gaps(&start);
        assert!(
            found
                .iter()
                .any(|gap| gap.0 == 1 && gap.1.as_deref() == Some(FONT)),
            "{found:?}"
        );
        assert_eq!(gaps(&start), found);
        let first = start.model().order()[0];
        let edited = doc.edit(start.version(), |tx| {
            tx.replace(first, Object::Paragraph(REVISED.into()))
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let mut again = Session::default();
        let copy = again.open_encrypted_bytes(&saved, PASSWORD.as_bytes())?;
        assert_eq!(gaps(&again.document(copy)?.snapshot()?), found);
        Ok(saved)
    })?;
    check_closed(&saved);
    let mut again = Session::default();
    assert_eq!(again.open_bytes(&saved), Err(Error::CredentialRequired));
    let id = again.open_encrypted_bytes(&saved, PASSWORD.as_bytes())?;
    assert_eq!(again.encryption(id)?, Some(profile(format)));
    assert_eq!(again.part(id, OPAQUE)?, DATA);
    let page = String::from_utf8_lossy(again.part(id, PAGE)?).into_owned();
    assert!(page.contains(FONT) && page.contains(&address) && page.contains(REVISED));

    // With macros the letter is read-only. Content that cannot be inspected blocks the clean copy.
    let open = |bytes: &[u8], unknown: bool| {
        with_file(bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: Some(PASSWORD.as_bytes()),
            })?;
            let doc = session.document(id)?;
            let start = doc.snapshot()?;
            assert!(doc.is_read_only());
            for target in [SaveTarget::Original, SaveTarget::NewFile] {
                assert_eq!(session.encode(&start, target).err(), Some(Error::ReadOnly));
            }
            let plan = session.plan_macro_free_copy(&start);
            if unknown {
                assert_eq!(plan.err(), Some(Error::Unrepresentable));
                return Ok(Vec::new());
            }
            let plan = plan?;
            assert_eq!(plan.encode(false), Err(Error::ConfirmationRequired));
            plan.encode(true)
        })
    };
    for unknown in [true, false] {
        let macros = project(&letter(DOCM, &address, unknown)?)?;
        let copy = open(&encrypt(&macros, format, PASSWORD), unknown)?;
        if unknown {
            continue;
        }
        check_closed(&copy);
        let id = again.open_encrypted_bytes(&copy, PASSWORD.as_bytes())?;
        assert!(!again.document(id)?.is_read_only());
        assert!(!again.parts(id)?.any(|part| part.name == "aux/project.bin"));
    }
    let request = listener.accept().map(drop).map_err(|error| error.kind());
    assert_eq!(request, Err(ErrorKind::WouldBlock));
    Ok(())
}
