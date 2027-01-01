use super::*;

fn reject_damaged_odp_styles(change: impl Fn(&str, &str) -> Option<String>) -> Result<()> {
    use OdfVersion::*;
    for (version, number) in [
        (V1_4, "1.4"),
        (V1_2, "1.2"),
        (V1_3, "1.3"),
        (V1_4Extended, "1.4"),
    ] {
        let (package, doc) = Package::create(Odp(version))?;
        let source = package.encode(&doc.snapshot()?)?;
        let mut files = vec![
            ("mimetype", part(&source, "mimetype")?),
            (
                "META-INF/manifest.xml",
                part(&source, "META-INF/manifest.xml")?,
            ),
            ("content.xml", part(&source, "content.xml")?),
        ];
        let original = part(&source, "styles.xml")?;
        if let Some(styles) = change(&original, number) {
            assert_ne!(styles, original);
            files.push(("styles.xml", styles));
        }
        let bytes = pack(files)?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let before = session.document(id)?.snapshot()?;
        assert_eq!(
            session.open_first_bytes(&bytes, 1),
            Err(Error::InvalidPackage),
            "{version:?}"
        );
        assert_eq!(session.open_bytes(&bytes), Err(Error::InvalidPackage));
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
        assert_eq!(eoc::repair_copy(&bytes), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn missing_declared_master_styles_prevent_presentation_open() -> Result<()> {
    reject_damaged_odp_styles(|_, _| None)
}

#[test]
fn presentation_styles_must_use_the_content_version() -> Result<()> {
    for changed in [r#"office:version="9.9""#, "", r#"office:version="1.3""#] {
        reject_damaged_odp_styles(|xml, number| {
            let from = format!(r#"office:version="{number}""#);
            let to = if changed == from {
                r#"office:version="1.4""#
            } else {
                changed
            };
            Some(xml.replace(&from, to))
        })?;
    }
    Ok(())
}

#[test]
fn presentation_pages_require_their_named_master_and_layout() -> Result<()> {
    for name in ["Default", "pm1"] {
        reject_damaged_odp_styles(|xml, _| {
            Some(xml.replace(&format!(r#"style:name="{name}""#), r#"style:name="m2""#))
        })?;
    }
    Ok(())
}
