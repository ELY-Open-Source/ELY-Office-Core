//! Presentations of PowerPoint as ODP. The text states what it had from masters and themes.
use eoc::model::Model;
use eoc::{ConversionSubject, FileFormat, OdfVersion, Session};

/// Text, size, color and font of every paragraph of every text box, as they show.
fn shown(model: &Model) -> Vec<String> {
    let mut found = Vec::new();
    for &id in model.order() {
        if model.effective_box(id).is_err() {
            continue;
        }
        let content = model.presented_box(id).unwrap();
        for paragraph in &content.paragraphs {
            let text = &content.text()[paragraph.bytes.clone()];
            let runs: Vec<_> = paragraph
                .formats
                .iter()
                .map(|run| {
                    let format = &run.format;
                    (
                        run.bytes.clone(),
                        format.font_size_hundredths_pt,
                        format.color_rgb,
                        format.font_family.clone(),
                        format.bold,
                    )
                })
                .collect();
            found.push(format!("{text} {:?} {runs:?}", paragraph.alignment));
        }
    }
    found
}

#[test]
fn slides_keep_what_their_text_gets_from_masters_and_themes_in_odp() {
    let bytes = include_bytes!("../../../tests/fixtures/show.pptx");
    for version in [OdfVersion::V1_2, OdfVersion::V1_4] {
        let mut session = Session::default();
        let id = session.open_bytes(bytes).unwrap();
        let before = session.document(id).unwrap().snapshot().unwrap();
        let plan = session
            .plan_conversion(&before, FileFormat::Odp(version))
            .unwrap();
        assert!(
            plan.differences()
                .iter()
                .any(|d| d.subject == ConversionSubject::Theme)
        );
        let saved = plan.encode_confirmed().unwrap();
        let mut reader = Session::default();
        let id = reader.open_bytes(&saved).unwrap();
        let after = reader.document(id).unwrap().snapshot().unwrap();
        assert!(after.model().slide_design().themes.is_empty());
        let wanted = shown(before.model());
        assert!(wanted.len() > 1, "{wanted:?}");
        assert_eq!(shown(after.model()), wanted);
    }
}
