use super::*;
use crate::{decode_image, decode_image_with_fonts, decode_picture, picture_data};
use eoc_model::PictureData;
use std::sync::Arc;

fn svg(body: &str) -> Vec<u8> {
    format!(r#"<svg xmlns="{SVG_NS}" xmlns:xlink="http://www.w3.org/1999/xlink" width="24" height="16">{body}</svg>"#).into_bytes()
}

#[test]
fn local_gradients_geometry_clips_and_alpha_are_rasterized() -> Result<(), ImageError> {
    let bytes = svg(
        r##"<defs><linearGradient id="g"><stop stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient><clipPath id="cut"><rect width="22" height="12"/></clipPath><path id="box" d="M0 0h24v16h-24z"/></defs><use xlink:href="#box" fill="url(#g)" opacity=".5" clip-path="url(#cut)"/>"##,
    );
    let data = picture_data(bytes.clone().into())?;
    assert_eq!(data.bytes(), bytes);
    let decoded = decode_picture(&data)?;
    assert_eq!(decoded.format, ImageFormat::Svg);
    assert_eq!(decoded.notice(), None);
    assert_eq!((decoded.page.width, decoded.page.height), (24, 16));
    let rgba = decoded.page.rgba;
    assert!(rgba[0] > 220 && rgba[1] == 0 && rgba[2] < 30 && (127..=128).contains(&rgba[3]));
    assert!(rgba[20 * 4 + 2] > 200);
    assert_eq!(rgba[22 * 4 + 3], 0);
    assert_eq!(rgba[12 * 24 * 4 + 3], 0);
    assert_eq!(decode_image(&bytes, 1), Err(ImageError::InvalidPage));
    let wrong = PictureData::new(bytes.into(), 24, 15).unwrap();
    assert_eq!(decode_picture(&wrong), Err(ImageError::DimensionMismatch));
    Ok(())
}

#[test]
fn no_script_event_network_file_nested_svg_or_dtd() {
    for body in [
        "<script/>",
        "<foreignObject/>",
        "<path onLoad='x'/>",
        "<image xlink:href='file:///example.png'/>",
        "<image href='../image.jpg'/>",
        "<image href='https://example.invalid/i.png'/>",
        "<image href='data:image/svg+xml;base64,PHN2Zy8+'/>",
        "<use href='other.svg#x'/>",
        "<style>@import 'example.css'</style>",
        "<style>.a{fill:uRl(https://example.invalid/i)}</style>",
        "<path fill='url(../resource.svg#id)'/>",
        "<g xml:base='file:///a/'/>",
    ] {
        assert_eq!(
            decode_image(&svg(body), 0),
            Err(ImageError::ExternalContent),
            "{body}"
        );
    }
    for header in [
        "<!DOCTYPE svg [<!ENTITY name 'x'>]>",
        "<?xml-stylesheet href='a.css'?>",
    ] {
        let mut bytes = header.as_bytes().to_vec();
        bytes.extend(svg(""));
        assert_eq!(decode_image(&bytes, 0), Err(ImageError::ExternalContent));
    }
}

#[test]
fn svg_dimensions_are_bounded_before_allocation() {
    let bytes = format!(r#"<svg xmlns="{SVG_NS}" width="100000" height="100000"/>"#);
    assert_eq!(
        decode_image(bytes.as_bytes(), 0),
        Err(ImageError::ResourceLimit)
    );
    assert_eq!(
        pixel_bytes(u32::MAX, u32::MAX),
        Err(ImageError::ResourceLimit)
    );
    assert_eq!(pixel_bytes(0, 1), Err(ImageError::InvalidData));
    assert_eq!(decode_image(b"<html/>", 0), Err(ImageError::InvalidData));
    assert_eq!(
        decode_image(
            &svg("<image href='data:image/png;base64,eA==' width='1' height='1'/>"),
            0
        ),
        Err(ImageError::Unsupported)
    );
}

#[test]
fn text_uses_only_supplied_font_bytes() -> Result<(), ImageError> {
    let bytes = svg("<text x='1' y='12' font-size='12'>A</text>");
    let original = picture_data(Arc::from(bytes.as_slice()))?;
    assert_eq!(
        decode_picture(&original),
        Err(ImageError::Font(eoc_text::LayoutError::MissingFont))
    );
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    let page = decode_image_with_fonts(&bytes, 0, &fonts)?.page;
    assert!(
        page.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0)
    );
    Ok(())
}

#[test]
fn shapes_too_far_out_are_refused_and_large_ones_are_drawn() -> Result<(), ImageError> {
    for (reach, seen) in [("2000000", true), ("8000000", false), ("4294967295", false)] {
        for shape in [
            format!(r##"<circle cx="{reach}" cy="8" r="{reach}" fill="#00ff00"/>"##),
            format!(
                r##"<g clip-path="url(#c)"><rect width="24" height="16" fill="#00ff00"/></g><clipPath id="c"><circle cx="{reach}" cy="8" r="{reach}"/></clipPath>"##
            ),
        ] {
            let found = decode_image(&svg(&shape), 0);
            if seen {
                let rgba = found?.page.rgba;
                assert_eq!(rgba[(8 * 24 + 12) * 4..][..4], [0, 255, 0, 255], "{shape}");
            } else {
                assert_eq!(found, Err(ImageError::Unsupported), "{shape}");
            }
        }
    }
    Ok(())
}
