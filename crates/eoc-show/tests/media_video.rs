use std::num::NonZeroU64;

use eoc_model::{
    AnimationEffect, Crop, Document, Drawing, MediaKind, MediaSource, Model, ModelError, Object,
    ObjectId, Picture, PictureData, Shadow, Shape, SlideAnimation, SlideMedia, SlideSize, Snapshot,
};
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Viewport,
};
use eoc_show::media::video::VideoFrame;
use eoc_show::preview::{Error, Layer, compose};
use eoc_show::timeline::{Part, Timeline, Trigger};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];
const CLEAR: [u8; 4] = [0; 4];

fn rectangle(x: i64, width: u64, shape: Shape) -> Drawing {
    Drawing {
        left_emu: x * PX,
        top_emu: 0,
        width_emu: width * PX as u64,
        height_emu: 4 * PX as u64,
        shape,
    }
}

/// An 8 by 4 page with a video on the left half and a marker over its last column.
fn page(crop: Crop, fade: bool) -> (Snapshot, ObjectId, ObjectId) {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 8 * PX as u64,
            height_emu: 4 * PX as u64,
        })
        .unwrap();
    let poster = Shape::Picture(Picture {
        data: PictureData::new([1u8].as_slice().into(), 1, 1).unwrap(),
        crop,
        alt_text: String::new(),
    });
    let video = model
        .insert(Object::Drawing(rectangle(0, 4, poster)))
        .unwrap();
    model
        .record_slide_media(
            video,
            SlideMedia::new(
                MediaKind::Video,
                MediaSource::local("ABC.mp4".into()).unwrap(),
            ),
        )
        .unwrap();
    let marker = model
        .insert(Object::Drawing(rectangle(3, 1, Shape::Rectangle)))
        .unwrap();
    if fade {
        model
            .set_slide_animations(
                slide,
                vec![SlideAnimation::new(video, AnimationEffect::Appear)],
            )
            .unwrap();
    }
    (
        Document::new(model).unwrap().snapshot().unwrap(),
        video,
        marker,
    )
}

fn tile(snapshot: &Snapshot, id: ObjectId) -> CpuTile {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(8 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(4 * PX as u64).unwrap(),
    };
    DisplayList::new(
        snapshot,
        0,
        layout,
        Viewport::new(8, 4, 1., 1.).unwrap(),
        &[Draw::Drawing {
            id,
            angle: 0,
            rgba: BLUE,
        }],
    )
    .unwrap()
    .paint(
        DeviceRect {
            x: 0,
            y: 0,
            width: 8,
            height: 4,
        },
        1 << 20,
    )
    .unwrap()
}

fn row(pixels: &[u8], y: usize) -> Vec<[u8; 4]> {
    pixels.as_chunks::<4>().0[y * 8..y * 8 + 8].to_vec()
}

#[test]
fn a_video_keeps_its_crop_and_stays_below_the_objects_above_it() {
    let (snapshot, video, marker) = page(Crop::new(50_000, 0, 0, 0).unwrap(), false);
    let slide = snapshot.model().slides()[0];
    let pixels = [RED, RED, GREEN, WHITE, RED, RED, GREEN, WHITE].concat();
    let frame = VideoFrame::new(&snapshot, video, 4, 2, &pixels).unwrap();
    let time = Timeline::new(&snapshot, slide).unwrap().sample(0).unwrap();
    let top = tile(&snapshot, marker);
    let output = compose(&time, &[Layer::Video(&frame), Layer::Static(&top)]).unwrap();
    for y in 0..4 {
        assert_eq!(
            row(&output, y),
            [GREEN, GREEN, WHITE, BLUE, CLEAR, CLEAR, CLEAR, CLEAR]
        );
    }
    let full = frame.clone().fill_page(&snapshot).unwrap();
    let output = compose(&time, &[Layer::Static(&top), Layer::Video(&full)]).unwrap();
    assert_eq!(
        row(&output, 0),
        [CLEAR, CLEAR, GREEN, GREEN, WHITE, WHITE, CLEAR, CLEAR]
    );
    assert_eq!(
        VideoFrame::new(&snapshot, video, 4, 3, &pixels).err(),
        Some(ModelError::InvalidMedia)
    );
    assert_eq!(
        VideoFrame::new(&snapshot, marker, 4, 2, &pixels).err(),
        Some(ModelError::InvalidMedia)
    );
    let (other, video, _) = page(Crop::default(), false);
    let stale = VideoFrame::new(&other, video, 4, 2, &pixels).unwrap();
    assert_eq!(
        compose(&time, &[Layer::Static(&top), Layer::Video(&stale)]).err(),
        Some(Error::IncompatibleFrames)
    );
}

#[test]
fn a_video_follows_the_entrance_of_its_object() {
    let (snapshot, video, marker) = page(Crop::default(), true);
    let slide = snapshot.model().slides()[0];
    let pixels = [RED; 8].concat();
    let frame = VideoFrame::new(&snapshot, video, 4, 2, &pixels).unwrap();
    let top = tile(&snapshot, marker);
    let mut time = Timeline::new(&snapshot, slide).unwrap();
    let layers = [Layer::Video(&frame), Layer::Static(&top)];
    let hidden = compose(&time.sample(0).unwrap(), &layers).unwrap();
    assert_eq!(row(&hidden, 0)[..4], [CLEAR, CLEAR, CLEAR, BLUE]);
    assert!(time.trigger(Trigger::Advance, 0).unwrap());
    let shown = compose(&time.sample(5000).unwrap(), &layers).unwrap();
    assert_eq!(row(&shown, 0)[..4], [RED, RED, RED, BLUE]);
}

#[test]
fn a_rotated_or_flipped_object_turns_its_video() {
    let (snapshot, video, marker) = page(Crop::default(), false);
    let turned = snapshot
        .preview_edit(|tx| {
            let mut style = tx
                .model()
                .drawing_style(video)?
                .cloned()
                .unwrap_or_default();
            style.flip_x = true;
            tx.set_drawing_style(video, style)
        })
        .unwrap();
    let pixels = [RED, RED, GREEN, GREEN].concat();
    let frame = VideoFrame::new(&turned, video, 4, 1, &pixels).unwrap();
    let time = Timeline::new(&turned, turned.model().slides()[0])
        .unwrap()
        .sample(0)
        .unwrap();
    let top = tile(&turned, marker);
    let output = compose(&time, &[Layer::Video(&frame), Layer::Static(&top)]).unwrap();
    assert_eq!(row(&output, 0)[..4], [GREEN, GREEN, RED, BLUE]);
}

#[test]
fn a_scaled_video_shrinks_toward_the_center_of_its_object_and_shadow() {
    let (snapshot, video, marker) = page(Crop::default(), true);
    let shaded = snapshot
        .preview_edit(|tx| {
            let mut style = tx
                .model()
                .drawing_style(video)?
                .cloned()
                .unwrap_or_default();
            style.shadow = Some(Shadow {
                offset_emu: [4 * PX, 0],
                blur_emu: 0,
                rgba: BLUE,
                ..Shadow::default()
            });
            tx.set_drawing_style(video, style)
        })
        .unwrap();
    let pixels = [RED; 8].concat();
    let video_frame = VideoFrame::new(&shaded, video, 4, 2, &pixels).unwrap();
    let mut time = Timeline::new(&shaded, shaded.model().slides()[0]).unwrap();
    assert!(time.trigger(Trigger::Advance, 0).unwrap());
    let mut frame = time.sample(5000).unwrap();
    frame.layers.get_mut(&(video, Part::Object)).unwrap().scale = 0.5;
    let top = tile(&shaded, marker);
    let output = compose(&frame, &[Layer::Video(&video_frame), Layer::Static(&top)]).unwrap();
    assert_eq!(row(&output, 1)[..4], [CLEAR, CLEAR, RED, BLUE]);
    assert_eq!(row(&output, 0)[..4], [CLEAR, CLEAR, CLEAR, BLUE]);
}
