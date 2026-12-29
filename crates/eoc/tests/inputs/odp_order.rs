use super::*;

#[test]
fn reopened_frame_copies_stay_on_their_invisible_layer() -> Result<()> {
    let layer =
        r#"<draw:layer-set><draw:layer draw:name="2" draw:display="none"/></draw:layer-set>"#;
    for format in formats().filter(|f| matches!(f, Odp(_))) {
        let (_, bytes) = blank_and_first(format, ORIGINAL)?;
        let content = part(&bytes, "content.xml")?.replace(
            "<draw:frame ",
            &format!(r#"{layer}<draw:frame draw:layer="2" "#),
        );
        let input = with_parts(&bytes, &[("content.xml", content.as_bytes())])?;
        let (single, both) = super::slide_order::copy_delete_undo(&input, format)?;
        for (output, count) in [(&single, 1), (&both, 2)] {
            let saved = part(output, "content.xml")?;
            assert_eq!(saved.matches(layer).count(), 1);
            assert_eq!(saved.matches(r#"draw:layer="2""#).count(), count);
        }
    }
    Ok(())
}
