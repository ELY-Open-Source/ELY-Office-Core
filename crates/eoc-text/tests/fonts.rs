use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use eoc_text::{
    Axis, Cluster, FontEnvironment, FontIssue, FontIssueKind, Fonts, LayoutError, Paragraph,
    TextStyle,
};
use ttf_parser::{RawFace, Tag};

const LATIN: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));
const HEBREW: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Hebr/font.ttf"
));

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fonts")
}

fn style(family: &str) -> TextStyle {
    TextStyle {
        families: vec![family.into()],
        size_emu: 1000,
        ..TextStyle::default()
    }
}

fn single(fonts: &mut Fonts, text: &str, style: &TextStyle) -> Cluster {
    let mut result = fonts
        .layout(text, style, &[], &Paragraph::new(5000, 1200))
        .unwrap();
    assert!(result.issues.is_empty());
    assert_eq!(result.lines.len(), 1);
    let line = result.lines.pop().unwrap();
    assert_eq!(line.clusters.len(), 1);
    let cluster = line.clusters.into_vec().pop().unwrap();
    assert_eq!(cluster.bytes, 0..text.len());
    assert_eq!(cluster.glyphs.len(), 1);
    assert_ne!(cluster.glyphs[0].id, 0);
    cluster
}

#[test]
fn recursive_discovery_skips_license_files_and_reports_missing_roots_without_losing_faces() {
    let mut fonts = Fonts::default();
    let root = fixtures();
    let found = fonts.discover(&root);
    assert!(found.failures.is_empty(), "{:?}", found.failures);
    assert_eq!(found.faces.len(), 9);
    let environment = fonts.environment();
    assert!(found.faces.iter().all(|id| !id.embedded && id.index == 0));
    let mut names: Vec<_> = fonts
        .faces()
        .map(|(_, info)| info.names[0].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "EOC-Arab", "EOC-Deck", "EOC-Deva", "EOC-Hans", "EOC-Hant", "EOC-Hebr", "EOC-Jpan",
            "EOC-Kore", "EOC-Latn",
        ]
    );
    let latin = fonts.load_file(&root.join("Latn/font.ttf")).unwrap()[0];
    assert!(found.faces.contains(&latin));
    assert!(fonts.bytes(latin).unwrap() == LATIN);
    assert!(fonts.covers(latin, 'A').unwrap());
    assert!(!fonts.covers(latin, 'א').unwrap());
    let again = fonts.discover(&root);
    assert!(again.failures.is_empty());
    assert_eq!(again.faces, found.faces);
    assert_eq!(fonts.faces().count(), 9);
    let missing = root.join("absent-font-directory");
    let failed = fonts.discover(&missing);
    assert!(failed.faces.is_empty());
    assert_eq!(
        failed.failures,
        [(missing, LayoutError::Io(ErrorKind::NotFound))]
    );
    assert_eq!(fonts.faces().count(), 9);
    assert_eq!(single(&mut fonts, "A", &style("EOC-Latn")).font, latin);
    assert_eq!(fonts.environment(), environment);
}

#[test]
fn discovery_registers_the_same_faces_and_failures_for_any_number_of_threads() {
    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::current_exe()
        .unwrap()
        .with_extension(format!("{}.discovery", std::process::id()));
    let folder = Folder(root);
    let inner = folder.0.join("inner");
    fs::create_dir_all(&inner).unwrap();
    fs::write(folder.0.join("a.ttf"), LATIN).unwrap();
    fs::write(inner.join("copy.TTF"), LATIN).unwrap();
    fs::write(inner.join("b.otf"), HEBREW).unwrap();
    fs::write(folder.0.join("broken.ttf"), &LATIN[..200]).unwrap();
    fs::write(folder.0.join("empty.ttc"), []).unwrap();
    fs::write(folder.0.join("notes.txt"), LATIN).unwrap();
    let scan = |threads| {
        let mut fonts = Fonts::default();
        let found = eoc_model::parallel::with_limit(NonZeroUsize::new(threads).unwrap(), || {
            fonts.discover(&folder.0)
        });
        assert_eq!(fonts.faces().count(), 2);
        for &id in &found.faces {
            assert!(!id.embedded && fonts.bytes(id).is_ok());
        }
        (found.faces, found.failures, fonts.environment())
    };
    let serial = scan(1);
    assert_eq!(serial.0.len(), 2);
    let failed: Vec<_> = serial
        .1
        .iter()
        .map(|(path, error)| (path.file_name().unwrap().to_str().unwrap(), *error))
        .collect();
    assert_eq!(
        failed,
        [
            ("broken.ttf", LayoutError::InvalidFont),
            ("empty.ttc", LayoutError::InvalidFont)
        ]
    );
    for threads in [2, 8] {
        assert_eq!(scan(threads), serial);
    }
}

#[test]
fn environment_tracks_normalized_family_names_even_when_the_selected_id_is_unchanged() {
    let mut fonts = Fonts::default();
    let empty: FontEnvironment = fonts.environment();
    let latin = fonts.add_embedded(LATIN.into()).unwrap()[0];
    let unnamed = fonts.environment();
    assert_ne!(empty, unnamed);
    let request = style("EOC-Absent");
    let missing = fonts
        .layout("ffi", &request, &[], &Paragraph::new(5000, 1200))
        .unwrap();
    assert_eq!(missing.issues[0].kind, FontIssueKind::MissingFont);
    assert_eq!(missing.issues[0].used, latin);
    assert_eq!(fonts.environment(), unnamed);
    assert_eq!(
        fonts.add_embedded_as("EOC-Absent", LATIN.into()).unwrap(),
        [latin]
    );
    let named = fonts.environment();
    assert_ne!(named, unnamed);
    assert_eq!(single(&mut fonts, "ffi", &request).font, latin);
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(
        fonts.add_embedded_as(" eoc-ABSENT ", LATIN.into()).unwrap(),
        [latin]
    );
    assert_eq!(fonts.environment(), named);
    fonts.add_embedded_as("EOC", LATIN.into()).unwrap();
    let both = fonts.environment();
    assert_ne!(both, named);
    fonts.add_embedded(HEBREW.into()).unwrap();
    assert_ne!(fonts.environment(), both);
    fonts.alias("Straße", "EOC").unwrap();
    fonts.alias("EOC-CJK", "EOC-Hebr").unwrap();
    let saved = fonts.environment();
    let mut other = Fonts::default();
    other.alias("eoc-cjk", "eoc-hebr").unwrap();
    other.alias(" STRASSE ", "eoc").unwrap();
    other.add_embedded(HEBREW.into()).unwrap();
    other.add_embedded_as("EOC", LATIN.into()).unwrap();
    other.add_embedded_as("eoc-absent", LATIN.into()).unwrap();
    assert_eq!(other.environment(), saved);
    assert_eq!(single(&mut other, "ffi", &style("Straße")).font, latin);
    assert_eq!(other.environment(), saved);
    assert!(!format!("{saved:?}").contains("eoc-absent"));
    other.alias("Straße", "EOC-Hebr").unwrap();
    assert_ne!(other.environment(), saved);
    assert_eq!(fonts.environment(), saved);
    assert_eq!(Fonts::default().environment(), empty);
}

#[test]
fn identical_file_and_embedded_faces_have_distinct_lifetimes_and_cache_entries() {
    let mut fonts = Fonts::default();
    let path = fixtures().join("Latn/font.ttf");
    let file = fonts.load_file(&path).unwrap()[0];
    let on_disk = fonts.environment();
    let base = style("EOC-Latn");
    let first = single(&mut fonts, "ffi", &base);
    assert_eq!(first.font, file);
    assert_eq!(first.glyphs[0].id, 369);
    assert_eq!(fonts.cache_entries(), 1);

    let embedded = fonts.add_embedded(LATIN.into()).unwrap()[0];
    let both = fonts.environment();
    assert_ne!(on_disk, both);
    let mut document = Fonts::default();
    document.add_embedded(LATIN.into()).unwrap();
    assert_ne!(on_disk, document.environment());
    assert!(embedded.embedded);
    assert!(!file.embedded);
    assert_eq!(file.digest, embedded.digest);
    assert_eq!(file.index, embedded.index);
    assert_eq!(fonts.info(file).unwrap(), fonts.info(embedded).unwrap());
    assert_eq!(fonts.add_embedded(LATIN.into()).unwrap(), [embedded]);
    assert_eq!(fonts.load_file(&path).unwrap(), [file]);
    assert_eq!(fonts.environment(), both);
    assert_eq!(fonts.faces().count(), 2);
    let preferred = single(&mut fonts, "ffi", &base);
    assert_eq!(preferred.font, embedded);
    assert_eq!(preferred.glyphs, first.glyphs);
    assert_eq!(fonts.cache_entries(), 2);
    assert_eq!(single(&mut fonts, "ffi", &base), preferred);
    assert_eq!(fonts.cache_entries(), 2);

    assert!(fonts.remove(embedded));
    assert!(!fonts.remove(embedded));
    assert_eq!(fonts.environment(), on_disk);
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(fonts.info(embedded), Err(LayoutError::MissingFont));
    assert_eq!(fonts.bytes(embedded), Err(LayoutError::MissingFont));
    assert_eq!(fonts.covers(embedded, 'f'), Err(LayoutError::MissingFont));
    assert_eq!(single(&mut fonts, "ffi", &base), first);
    assert_eq!(fonts.cache_entries(), 1);
    assert!(fonts.remove(file));
    assert_eq!(fonts.environment(), Fonts::default().environment());
    assert_eq!(fonts.cache_entries(), 0);
    assert_eq!(
        fonts.layout("ffi", &base, &[], &Paragraph::new(5000, 1200)),
        Err(LayoutError::MissingFont)
    );
}

#[test]
fn alias_chains_resolve_localized_names_reject_cycles_and_retarget_cached_text() {
    let mut fonts = Fonts::default();
    let hans = fonts.load_file(&fixtures().join("Hans/font.ttf")).unwrap()[0];
    let hant = fonts.load_file(&fixtures().join("Hant/font.ttf")).unwrap()[0];
    assert!(
        fonts
            .info(hans)
            .unwrap()
            .names
            .iter()
            .any(|n| n == "EOC-形势")
    );
    assert!(fonts.covers(hans, '漢').unwrap() && fonts.covers(hant, '漢').unwrap());
    fonts.alias(" Straße ", "EOC-CJK").unwrap();
    fonts.alias("eoc-cjk", "EOC-形势").unwrap();
    let environment = fonts.environment();
    let request = style("STRASSE");
    let first = single(&mut fonts, "漢", &request);
    assert_eq!(first.font, hans);
    for (alias, family) in [
        ("eoc-CJK", "Straße"),
        ("EOC-形势", "strasse"),
        ("X", " x "),
        ("", "EOC-Hans"),
        ("A", "   "),
        ("A\0B", "EOC-Hant"),
        ("A", "B\nC"),
    ] {
        assert_eq!(fonts.alias(alias, family), Err(LayoutError::InvalidStyle));
    }
    assert_eq!(single(&mut fonts, "漢", &request), first);
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(fonts.environment(), environment);
    fonts.alias("EOC-CJK", "EOC-Hant").unwrap();
    assert_ne!(fonts.environment(), environment);
    assert_eq!(single(&mut fonts, "漢", &request).font, hant);
    assert_eq!(fonts.cache_entries(), 2);
    assert_eq!(single(&mut fonts, "漢", &style("EOC-形势")), first);
    assert_eq!(request.families, ["STRASSE"]);
    fonts.alias("EOC-CJK", "EOC-形势").unwrap();
    assert_eq!(fonts.environment(), environment);
    assert_eq!(fonts.cache_entries(), 2);
}

#[test]
fn requested_family_order_precedes_embedding_and_missing_names_survive_in_diagnostics() {
    let mut fonts = Fonts::default();
    let latin = fonts.load_file(&fixtures().join("Latn/font.ttf")).unwrap()[0];
    let hebrew = fonts.add_embedded(HEBREW.into()).unwrap()[0];
    let mut request = style("EOC-Latn");
    request.families.push("EOC-Hebr".into());
    assert_eq!(single(&mut fonts, "-", &request).font, latin);
    request.families.reverse();
    assert_eq!(single(&mut fonts, "-", &request).font, hebrew);
    request.families[0] = "EOC-Absent".into();
    let p = Paragraph::new(5000, 1200);
    let substituted = fonts.layout("ffi", &request, &[], &p).unwrap();
    assert_eq!(substituted.lines[0].clusters[0].font, latin);
    assert_eq!(
        substituted.issues,
        [FontIssue {
            bytes: 0..3,
            kind: FontIssueKind::MissingFont,
            requested: Some("EOC-Absent".into()),
            used: latin,
        }]
    );
    fonts.alias("EOC-Absent", "EOC-Latn").unwrap();
    assert_eq!(single(&mut fonts, "ffi", &request).font, latin);
    assert_eq!(request.families, ["EOC-Absent", "EOC-Latn"]);
    for name in ["", "  "] {
        assert_eq!(
            fonts.layout("A", &style(name), &[], &p),
            Err(LayoutError::InvalidStyle)
        );
    }
}

#[test]
fn effective_weight_and_width_change_real_advances_and_equivalent_axes_reuse_shapes() {
    let mut fonts = Fonts::default();
    let id = fonts.add_embedded(LATIN.into()).unwrap()[0];
    let mut request = style("EOC-Latn");
    let regular = single(&mut fonts, "A", &request);
    assert_eq!(regular.font, id);
    assert_eq!(regular.advance, 639);
    request.style.weight = 900;
    let heavy = single(&mut fonts, "A", &request);
    assert_eq!(heavy.advance, 726);
    assert_eq!(fonts.cache_entries(), 2);
    request.style.width = 50;
    request.axes = vec![
        Axis {
            tag: *b"wght",
            value: 400.0,
        },
        Axis {
            tag: *b"GRAD",
            value: 42.0,
        },
    ];
    let narrow = single(&mut fonts, "A", &request);
    assert_eq!(narrow.advance, 450);
    assert_eq!(
        &*narrow.axes,
        &[
            Axis {
                tag: *b"wdth",
                value: 62.5
            },
            Axis {
                tag: *b"wght",
                value: 400.0
            },
        ]
    );
    assert_eq!(fonts.cache_entries(), 3);
    request.axes = vec![
        Axis {
            tag: *b"wdth",
            value: 130.0,
        },
        Axis {
            tag: *b"wght",
            value: 1000.0,
        },
    ];
    assert_eq!(single(&mut fonts, "A", &request), heavy);
    request.axes[1].value = 400.0;
    assert_eq!(single(&mut fonts, "A", &request), regular);
    assert_eq!(fonts.cache_entries(), 3);
}

// TTC v1 uses absolute offsets. Keep the default outlines and metrics as static faces.
fn collection(faces: &[(&[u8], u16)]) -> Vec<u8> {
    let tables = [
        b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"name", b"post",
    ];
    let mut bytes = b"ttcf\0\x01\0\0".to_vec();
    bytes.extend_from_slice(&(faces.len() as u32).to_be_bytes());
    bytes.resize(12 + faces.len() * 4, 0);
    for (index, &(data, weight)) in faces.iter().enumerate() {
        let source = RawFace::parse(data, 0).unwrap();
        let face_offset = bytes.len();
        let slot = 12 + 4 * index;
        bytes[slot..slot + 4].copy_from_slice(&(face_offset as u32).to_be_bytes());
        bytes.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        let count = tables.len() as u16;
        let selector = count.ilog2() as u16;
        let search = 16u16 << selector;
        for field in [count, search, selector, count * 16 - search] {
            bytes.extend_from_slice(&field.to_be_bytes());
        }
        let directory = bytes.len();
        bytes.resize(directory + tables.len() * 16, 0);
        for (i, tag) in tables.iter().copied().enumerate() {
            let table = source.table(Tag::from_bytes(tag)).unwrap();
            let start = bytes.len();
            bytes.extend_from_slice(table);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            let bold = weight >= 700;
            if tag == b"OS/2" {
                bytes[start + 4..start + 6].copy_from_slice(&weight.to_be_bytes());
                let selection = if bold {
                    0x20u16
                } else if weight == 400 {
                    0x40
                } else {
                    0
                };
                bytes[start + 62..start + 64].copy_from_slice(&selection.to_be_bytes());
            } else if tag == b"head" {
                bytes[start + 8..start + 12].fill(0);
                bytes[start + 44..start + 46].copy_from_slice(&u16::from(bold).to_be_bytes());
            }
            let checksum = bytes[start..]
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_be_bytes)
                .fold(0, u32::wrapping_add);
            let record = directory + 16 * i;
            bytes[record..record + 4].copy_from_slice(tag);
            bytes[record + 4..record + 8].copy_from_slice(&checksum.to_be_bytes());
            bytes[record + 8..record + 12].copy_from_slice(&(start as u32).to_be_bytes());
            bytes[record + 12..record + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
        }
    }
    bytes
}

#[test]
fn reloading_the_same_path_only_publishes_a_fully_valid_font() -> std::io::Result<()> {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let path = std::env::current_exe()?.with_extension(format!("{}.ttc", std::process::id()));
    let mut file = File::create_new(&path)?;
    let fixture = Fixture(path);
    let path = &fixture.0;
    let regular = collection(&[(LATIN, 400)]);
    file.write_all(&regular)?;
    drop(file);
    let mut fonts = Fonts::default();
    let first = fonts.load_file(path).unwrap()[0];
    let environment = fonts.environment();
    let mut broken = collection(&[(LATIN, 400), (HEBREW, 100)]);
    broken[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(path, &broken)?;
    assert_eq!(fonts.load_file(path), Err(LayoutError::InvalidFont));
    assert_eq!(fonts.environment(), environment);
    assert_eq!(fonts.bytes(first), Err(LayoutError::FontChanged));
    fs::write(path, &regular)?;
    let request = style("EOC-Latn");
    assert_eq!(single(&mut fonts, "A", &request).font, first);
    assert_eq!(fonts.environment(), environment);
    fs::write(path, broken)?;
    assert_eq!(fonts.load_file(path), Err(LayoutError::InvalidFont));
    assert_eq!(fonts.bytes(first).unwrap(), regular.as_slice());
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(fonts.environment(), environment);
    fs::write(path, collection(&[(LATIN, 700)]))?;
    let second = fonts.load_file(path).unwrap()[0];
    assert_ne!(second.digest, first.digest);
    assert_ne!(fonts.environment(), environment);
    assert_eq!(fonts.faces().count(), 1);
    assert_eq!(fonts.info(second).unwrap().style.weight, 700);
    assert_eq!(fonts.bytes(first), Err(LayoutError::MissingFont));
    assert_eq!(fonts.cache_entries(), 0);
    assert_eq!(single(&mut fonts, "A", &request).font, second);
    fs::write(path, regular)?;
    assert_eq!(fonts.load_file(path).unwrap(), [first]);
    assert_eq!(fonts.environment(), environment);
    assert_eq!(fonts.cache_entries(), 0);
    Ok(())
}

#[test]
fn identical_collection_bytes_and_family_names_do_not_hide_a_changed_face_index() {
    let data = collection(&[(LATIN, 400), (LATIN, 700)]);
    let mut fonts = Fonts::default();
    let ids = fonts.add_embedded(data.clone().into()).unwrap();
    assert_eq!(
        fonts.info(ids[0]).unwrap().names,
        fonts.info(ids[1]).unwrap().names
    );
    let full = fonts.environment();
    assert!(fonts.remove(ids[1]));
    let first = fonts.environment();
    assert_ne!(first, full);
    assert_eq!(fonts.add_embedded(data.into()).unwrap(), ids);
    assert_eq!(fonts.environment(), full);
    assert!(fonts.remove(ids[0]));
    assert_ne!(fonts.environment(), first);
}

#[test]
fn collection_faces_keep_distinct_coverage_shaping_and_cache_lifetimes() {
    let mut fonts = Fonts::default();
    let data = collection(&[(LATIN, 400), (HEBREW, 100)]);
    let ids = fonts.add_embedded(data.into()).unwrap();
    assert_eq!(ids.len(), 2);
    let (latin, hebrew) = (ids[0], ids[1]);
    assert_eq!((latin.index, hebrew.index), (0, 1));
    assert_eq!(latin.digest, hebrew.digest);
    assert!(latin.embedded && hebrew.embedded);
    assert_eq!(fonts.info(latin).unwrap().names[0], "EOC-Latn");
    assert_eq!(fonts.info(hebrew).unwrap().names[0], "EOC-Hebr");
    assert!(fonts.covers(latin, 'A').unwrap());
    assert!(!fonts.covers(latin, 'א').unwrap());
    assert!(fonts.covers(hebrew, 'א').unwrap());
    assert!(!fonts.covers(hebrew, 'A').unwrap());
    let first = single(&mut fonts, "A", &style("EOC-Latn"));
    let second = single(&mut fonts, "א", &style("EOC-Hebr"));
    assert_eq!((first.font, first.glyphs[0].id), (latin, 34));
    assert_eq!((second.font, second.glyphs[0].id), (hebrew, 1));
    assert_eq!(fonts.cache_entries(), 2);
    assert!(fonts.remove(latin));
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(single(&mut fonts, "א", &style("EOC-Hebr")), second);
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(&fonts.bytes(hebrew).unwrap()[..4], b"ttcf");
}

#[test]
fn css_weight_search_changes_direction_at_400_and_500_for_same_family_faces() {
    let mut fonts = Fonts::default();
    let data = collection(&[(LATIN, 300), (LATIN, 400), (LATIN, 500), (LATIN, 700)]);
    let faces = fonts.add_embedded(data.into()).unwrap();
    assert_eq!(faces.len(), 4);
    let mut request = style("EOC-Latn");
    for (weight, expected) in [
        (399, 0),
        (400, 1),
        (401, 2),
        (450, 2),
        (500, 2),
        (501, 3),
        (900, 3),
    ] {
        request.style.weight = weight;
        let selected = single(&mut fonts, "A", &request);
        assert_eq!(selected.font, faces[expected], "{weight}");
        assert!(selected.axes.is_empty());
    }
    assert_eq!(fonts.cache_entries(), 4);
    assert!(fonts.remove(faces[2]));
    assert_eq!(fonts.cache_entries(), 3);
    for weight in [401, 450, 500] {
        request.style.weight = weight;
        assert_eq!(single(&mut fonts, "A", &request).font, faces[1]);
    }
    assert_eq!(fonts.cache_entries(), 3);
}

#[test]
fn a_bad_second_face_does_not_publish_the_first_or_evict_an_existing_shape() {
    let mut fonts = Fonts::default();
    let existing = fonts.add_embedded(LATIN.into()).unwrap();
    let environment = fonts.environment();
    let request = style("EOC-Latn");
    let before = single(&mut fonts, "ffi", &request);
    let mut data = collection(&[(LATIN, 400), (HEBREW, 100)]);
    data[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(
        fonts.add_embedded(data.into()),
        Err(LayoutError::InvalidFont)
    );
    assert_eq!(
        fonts.add_embedded(collection(&[]).into()),
        Err(LayoutError::InvalidFont)
    );
    let oversized = b"ttcf\0\x01\0\0\0\0\x04\x01";
    assert_eq!(
        fonts.add_embedded(oversized.as_slice().into()),
        Err(LayoutError::ResourceLimit)
    );
    assert_eq!(
        fonts.faces().map(|(id, _)| id).collect::<Vec<_>>(),
        existing
    );
    assert_eq!(fonts.environment(), environment);
    assert_eq!(fonts.cache_entries(), 1);
    assert_eq!(single(&mut fonts, "ffi", &request), before);
    assert_eq!(fonts.cache_entries(), 1);
}

#[test]
fn windows_symbol_cmap_maps_low_bytes_only_for_an_explicit_family() {
    // One Windows symbol subtable, format 4, with U+F041 mapped to the fixture's gid 34.
    let words = [
        0u16,
        1,
        3,
        0,
        0,
        12,
        4,
        32,
        0,
        4,
        4,
        1,
        0,
        0xf041,
        0xffff,
        0,
        0xf041,
        0xffff,
        34u16.wrapping_sub(0xf041),
        1,
        0,
        0,
    ];
    let mut source = LATIN.to_vec();
    let record = source[12..]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .find(|r| &r[..4] == b"cmap")
        .unwrap();
    let offset = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
    record[12..16].copy_from_slice(&(2 * words.len() as u32).to_be_bytes());
    for (slot, word) in source[offset..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(words)
    {
        slot.copy_from_slice(&word.to_be_bytes());
    }
    let mut fonts = Fonts::default();
    let data = collection(&[(&source, 400)]);
    let symbol = fonts.add_embedded(data.into()).unwrap()[0];
    assert!(fonts.covers(symbol, 'A').unwrap());
    assert!(fonts.covers(symbol, '\u{f041}').unwrap());
    for absent in ['B', '\u{f042}', '\u{141}'] {
        assert!(!fonts.covers(symbol, absent).unwrap());
    }
    let named = style("EOC-Latn");
    let ascii = single(&mut fonts, "A", &named);
    let private = single(&mut fonts, "\u{f041}", &named);
    assert_eq!((ascii.font, private.font), (symbol, symbol));
    assert_eq!(ascii.glyphs[0].id, 34);
    assert_eq!(ascii.glyphs, private.glyphs);

    // Embedded faces normally outrank files, so an unrestricted fallback would pick the symbol.
    let ordinary = fonts.load_file(&fixtures().join("Latn/font.ttf")).unwrap()[0];
    let unnamed = TextStyle {
        families: Vec::new(),
        ..named.clone()
    };
    assert_eq!(single(&mut fonts, "A", &unnamed).font, ordinary);
    let missing = fonts
        .layout("A", &style("EOC-Absent"), &[], &Paragraph::new(5000, 1200))
        .unwrap();
    assert_eq!(missing.lines[0].clusters[0].font, ordinary);
    assert_eq!(
        missing.issues,
        [FontIssue {
            bytes: 0..1,
            kind: FontIssueKind::MissingFont,
            requested: Some("EOC-Absent".into()),
            used: ordinary,
        }]
    );
    assert_eq!(single(&mut fonts, "A", &named).font, symbol);
}

/// Of two installed files of one font the newer version is used, and both can be named.
#[test]
fn the_newer_of_two_installed_versions_of_a_font_is_used_and_both_are_named() {
    let head = RawFace::parse(LATIN, 0)
        .unwrap()
        .table_records
        .into_iter()
        .find(|record| record.tag == Tag::from_bytes(b"head"))
        .unwrap();
    let version = |revision: f64| {
        let mut data = LATIN.to_vec();
        let at = head.offset as usize + 4;
        data[at..at + 4].copy_from_slice(&((revision * 65_536.) as i32).to_be_bytes());
        data
    };
    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::current_exe().unwrap();
    let folder = Folder(root.with_extension(format!("{}.versions", std::process::id())));
    fs::create_dir_all(&folder.0).unwrap();
    for (old, new) in [(6.31, 11.31), (9.5, 10.25)] {
        fs::write(folder.0.join("a.ttf"), version(old)).unwrap();
        fs::write(folder.0.join("b.ttf"), version(new)).unwrap();
        let mut fonts = Fonts::default();
        assert_eq!(fonts.discover(&folder.0).faces.len(), 2);
        let found = fonts.candidates(&["EOC-Latn".into()], Default::default());
        let name = |id| fonts.file(id).unwrap().file_name().unwrap().to_owned();
        assert_eq!(name(found[0].0), "b.ttf");
        let versions = fonts.versions();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0], [found[0].0, found[1].0]);
        let revision = fonts.info(versions[0][1]).unwrap().revision;
        assert_eq!(revision, (old * 65_536.) as i32);
    }
}

/// The fonts folder of Windows can hold files that the system itself no longer uses.
#[cfg(windows)]
#[test]
fn every_system_font_of_windows_is_listed_in_the_registry() {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
    let listed: Vec<_> = [LOCAL_MACHINE, CURRENT_USER]
        .into_iter()
        .filter_map(|hive| {
            hive.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts")
                .ok()
        })
        .flat_map(|key| {
            let files = key.values().unwrap();
            files
                .map(|(_, file)| String::try_from(file).unwrap())
                .collect::<Vec<_>>()
        })
        .filter_map(|file| Some(Path::new(&file).file_name()?.to_ascii_lowercase()))
        .collect();
    let mut fonts = Fonts::default();
    let found = fonts.discover_system();
    assert!(!found.faces.is_empty());
    for id in found.faces {
        let file = fonts.file(id).unwrap();
        let name = file.file_name().unwrap().to_ascii_lowercase();
        assert!(listed.contains(&name), "{}", file.display());
    }
}
