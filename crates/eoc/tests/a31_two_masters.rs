//! Acceptance flow A31: a deck with two masters whose equal layouts order their body boxes differently.

#[path = "../../eoc-export/tests/support/plain.rs"]
mod plain;
use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;

use eoc::export::show::{Mode, Options, Order, Output};
use eoc::model::{
    BoxFit, EditTarget, Format, Object, ObjectId, SlideId, SlideRect, SlideThemeMode, Snapshot,
    ThemeColor,
};
use eoc::render::layout_slide_text;
use eoc::show::timeline::Timeline;
use eoc::text::Fonts;
use eoc::{FileError, SaveTarget, Session, SlidePasteTarget};

type Result<T = ()> = std::result::Result<T, FileError>;

const DECK: &[u8] = include_bytes!("../../../tests/fixtures/show.pptx");
const FACES: [&[u8]; 2] = [
    include_bytes!("../../../tests/fixtures/fonts/Deck/font.ttf"),
    include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf"),
];
/// One Chinese character of the test font.
const WORD: &str = "季";
const LEFT: i64 = 700_000;
const RIGHT: i64 = 6_400_000;

fn body(id: u32, index: u32, left: Option<i64>, text: &str) -> String {
    let place = left.map_or(String::new(), |x| {
        format!(
            r#"<a:xfrm><a:off x="{x}" y="5000000"/><a:ext cx="4800000" cy="900000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#
        )
    });
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="B{index}"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="{index}"/></p:nvPr></p:nvSpPr><p:spPr>{place}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN"/><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#
    )
}

/// The sample with two body boxes. `places` gives their positions in the layout.
fn deck(places: [i64; 2], dark: &str) -> Result<Vec<u8>> {
    let mut source = zip::ZipArchive::new(Cursor::new(DECK))?;
    let mut copy = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut entry = source.by_index(index)?;
        let name = entry.name()?.into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        let layout = name == "ppt/slideLayouts/slideLayout1.xml";
        if layout || name == "ppt/slides/slide2.xml" || name == "ppt/theme/theme1.xml" {
            let mut text = String::from_utf8(bytes).unwrap();
            if name.contains("theme") {
                text = text.replace("142F43", dark);
            } else {
                let place = |n: usize| layout.then_some(places[n]);
                text = text.replace("</p:spTree>", &body(20, 10, place(0), "概"));
                text = text.replace("</p:spTree>", &body(21, 11, place(1), "点"));
            }
            bytes = text.into_bytes();
        }
        // The test font holds only the characters of the first title.
        if name.ends_with(".xml") {
            let text = String::from_utf8(bytes).unwrap();
            let text = text.replace("现场互动计分", "季度演示概");
            bytes = text
                .replace("仅演讲者可见，先讲动画再播视频", "季度演示")
                .into_bytes();
        }
        copy.start_file(name, zip::write::SimpleFileOptions::default())?;
        copy.write_all(&bytes)?;
    }
    Ok(copy.finish()?.into_inner())
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for face in FACES {
        fonts.add_embedded(face.into()).unwrap();
    }
    fonts.alias("Arial", "EOC-Deck").unwrap();
    fonts
}

/// The title and the two body boxes, found by their texts.
fn boxes(snapshot: &Snapshot, page: SlideId) -> Result<[ObjectId; 3]> {
    let model = snapshot.model();
    let all = model.page_objects()?.remove(&page).unwrap();
    let mut title = None;
    let (mut a, mut b) = (None, None);
    for id in all {
        match EditTarget::Object(id).text(model) {
            Ok("概") => a = Some(id),
            Ok("点") => b = Some(id),
            Ok(_) => title = title.or(Some(id)),
            Err(_) => {}
        }
    }
    Ok([title.unwrap(), a.unwrap(), b.unwrap()])
}

fn left(snapshot: &Snapshot, id: ObjectId) -> Result<i64> {
    let Object::Drawing(drawing) = snapshot.model().object(id)? else {
        panic!()
    };
    Ok(SlideRect::from(drawing).left_emu)
}

fn color(snapshot: &Snapshot, id: ObjectId) -> Result<Option<[u8; 3]>> {
    let shown = snapshot.model().effective_box(id)?;
    let line = &shown.paragraphs[0];
    let own = line.formats.first().and_then(|run| run.format.color_rgb);
    Ok(own.or(line.format.color_rgb))
}

fn scale(snapshot: &Snapshot, id: ObjectId) -> Result<u32> {
    let shown = snapshot.model().effective_box(id)?;
    let laid = layout_slide_text(&mut fonts(), &shown);
    let laid = laid.unwrap_or_else(|error| panic!("{error:?} {shown:?}"));
    assert_eq!(laid.overflow, None);
    Ok(laid.scale)
}

fn reopen(snapshot: &Snapshot, session: &Session<'_>) -> Result<(Session<'static>, Snapshot)> {
    let bytes = session.encode(snapshot, SaveTarget::NewFile)?;
    let mut again = Session::default();
    let id = again.open_bytes(&bytes)?;
    let saved = again.document(id)?.snapshot()?;
    Ok((again, saved))
}

/// The show and all three paper forms accept the deck and give the expected number of pages.
fn output(snapshot: &Snapshot) {
    let slides = snapshot.model().slides().to_vec();
    for &slide in &slides {
        let timeline = Timeline::new(snapshot, slide).unwrap();
        assert_eq!(timeline.sample(0).unwrap().slide, slide);
    }
    for (mode, count) in [
        (Mode::Slides, slides.len()),
        (Mode::Notes, slides.len()),
        (
            Mode::Handouts {
                per_page: 3,
                order: Order::AcrossThenDown,
            },
            1,
        ),
    ] {
        let options = Options {
            mode,
            ..Options::default()
        };
        let mut faces = fonts();
        let output = Output::new(snapshot, &slides, &mut faces, &options).unwrap();
        assert_eq!(output.pages().len(), count, "{mode:?}");
        let pdf = plain::plain(&output.pdf(&mut || false).unwrap());
        let pdf = String::from_utf8_lossy(&pdf);
        assert_eq!(pdf.matches("/Type /Page ").count(), count, "{mode:?}");
    }
}

#[test]
fn a31_theme_layout_and_reset_reach_their_own_pages_and_text_never_shrinks_further() -> Result {
    let mut session = Session::default();
    let host = session.open_bytes(&deck([LEFT, RIGHT], "142F43")?)?;
    let donor = session.open_bytes(&deck([RIGHT, LEFT], "0000AA")?)?;
    let from = session.document(donor)?.snapshot()?;
    let start = session.document(host)?.snapshot()?;
    let (pasted, _) = session.paste_slides(
        start.version(),
        &from,
        &SlidePasteTarget::Slides {
            slides: vec![from.model().slides()[1]],
            at: 2,
        },
        SlideThemeMode::KeepSource,
    )?;
    let doc = session.document(host)?;
    let [_, ours, theirs] = pasted.model().slides() else {
        panic!()
    };
    let (ours, theirs) = (*ours, *theirs);
    let design = |snapshot: &Snapshot, page| -> Result<(String, String)> {
        let layout = snapshot.model().page_design(page)?.layout.clone().unwrap();
        let master = snapshot.model().slide_layout(page)?.unwrap().master.clone();
        Ok((layout, master))
    };
    let (own, other) = (design(&pasted, ours)?, design(&pasted, theirs)?);
    assert!(own.0 != other.0 && own.1 != other.1);
    let [title, a, b] = boxes(&pasted, ours)?;
    let [far, c, d] = boxes(&pasted, theirs)?;
    assert_eq!([left(&pasted, a)?, left(&pasted, b)?], [LEFT, RIGHT]);
    assert_eq!([left(&pasted, c)?, left(&pasted, d)?], [RIGHT, LEFT]);

    // A local colour stays. The theme change reaches the pages of its own master only.
    let end = EditTarget::Object(title).text(pasted.model())?.len();
    let marked = doc.edit(pasted.version(), |tx| {
        tx.set_text_format(
            title,
            0..end,
            Format {
                color_rgb: Some([7, 7, 7]),
                ..Format::default()
            },
        )
    })?;
    let foreign = color(&marked, far)?;
    let theme = |snapshot: &Snapshot, page| -> Result<[u8; 3]> {
        Ok(snapshot.model().slide_color(page, ThemeColor::Dark1)?)
    };
    assert_eq!(theme(&marked, theirs)?, [0, 0, 0xAA]);
    let themed = doc.edit(marked.version(), |tx| {
        let mut next = tx.model().slide_design().clone();
        let name = next.masters[&own.1].theme.clone().unwrap();
        let theme = next.themes.get_mut(&name).unwrap();
        theme.colors.insert(ThemeColor::Dark1, [1, 2, 3]);
        tx.set_slide_design(next)
    })?;
    assert_eq!(theme(&themed, ours)?, [1, 2, 3]);
    assert_eq!(theme(&themed, theirs)?, [0, 0, 0xAA]);
    assert_eq!(color(&themed, title)?, Some([7, 7, 7]));
    assert_eq!(color(&themed, far)?, foreign);

    // The other layout binds its boxes by index, so the two bodies change sides.
    let applied = doc.edit(themed.version(), |tx| tx.reapply_layout(ours, &other.0))?;
    assert_eq!([left(&applied, a)?, left(&applied, b)?], [RIGHT, LEFT]);
    assert_eq!(color(&applied, title)?, Some([7, 7, 7]));
    assert_eq!(EditTarget::Object(a).text(applied.model())?, "概");
    let reset = doc.edit(applied.version(), |tx| tx.reset_box_format(title))?;
    assert_ne!(color(&reset, title)?, Some([7, 7, 7]));

    // Grow the title until one more character needs another line and so a smaller scale.
    let mut fitted = doc.edit(reset.version(), |tx| {
        let mut design = tx.model().box_design(title)?.unwrap().clone();
        // The lowest scale of PowerPoint, and the only one that its files can ask for.
        design.properties.fit = Some(BoxFit::Shrink { minimum: 1_000 });
        design.properties.wrap = Some(true);
        design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(9_000);
        tx.set_box_design(title, design)?;
        tx.replace_utf8(EditTarget::Object(title), &[(0..end, WORD)])
    })?;
    let mut small = scale(&fitted, title)?;
    let mut at = WORD.len();
    let longer = loop {
        let longer = doc.edit(fitted.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(title), &[(at..at, WORD)])
        })?;
        let now = scale(&longer, title)?;
        if now < small {
            break longer;
        }
        assert!(at < 60 * WORD.len(), "the title never shrinks");
        (fitted, small, at) = (longer, now, at + WORD.len());
    };
    let back = doc.undo(longer.version())?;
    assert_eq!(scale(&back, title)?, small);
    output(&back);

    // Five rounds with the character added and removed. Neither size nor scale drifts.
    let size = |snapshot: &Snapshot, id| -> Result<Option<NonZeroU32>> {
        let shown = snapshot.model().effective_box(id)?;
        let line = &shown.paragraphs[0];
        let own = line.formats.first();
        Ok(own
            .and_then(|run| run.format.font_size_hundredths_pt)
            .or(line.format.font_size_hundredths_pt))
    };
    let expected = size(&back, title)?;
    let (mut holder, mut current) = reopen(&back, &session)?;
    for round in 1..=5 {
        let page = current.model().slides()[1];
        let [title, a, b] = boxes(&current, page)?;
        assert_eq!(size(&current, title)?, expected, "{round}");
        assert_eq!(scale(&current, title)?, small, "{round}");
        assert_eq!([left(&current, a)?, left(&current, b)?], [RIGHT, LEFT]);
        let doc = holder.document(current.version().document)?;
        let longer = doc.edit(current.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(title), &[(at..at, WORD)])
        })?;
        assert!(scale(&longer, title)? < small, "{round}");
        let shorter = doc.edit(longer.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(title), &[(at..at + WORD.len(), "")])
        })?;
        (holder, current) = reopen(&shorter, &holder)?;
    }
    output(&current);
    Ok(())
}
