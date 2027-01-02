use std::num::NonZeroU32;

use eoc_model::{Alignment, DiagnosticKind, Format, Object, Script, TextFormat, UnreadKind};

use super::*;
use crate::ConversionSubject;

fn paragraph(model: &Model, index: usize) -> Result<&str> {
    match model.object(model.order()[index])? {
        Object::Paragraph(text) => Ok(text),
        _ => Err(Error::Unrepresentable),
    }
}

fn text(source: &[u8], expected: &[&str]) -> Result<()> {
    let (model, _, total) = read(source, 0..usize::MAX)?;
    assert_eq!(total, expected.len());
    assert_eq!(model.order().len(), total);
    for (i, value) in expected.iter().enumerate() {
        assert_eq!(paragraph(&model, i)?, *value);
    }
    Ok(())
}

#[test]
fn delimiters_line_breaks_and_empty_paragraphs() -> Result<()> {
    text(br"{\rtf1}", &[""])?;
    text(br"{\rtf1\par\par}", &["", ""])?;
    text(
        b"{\\rtf1\\ansi  A\r\nB\\line C\\tab D\tE\\par\\par F\\\r\nG\\par}\r\n",
        &[" AB\nC\tD\tE", "", "F", "G"],
    )?;
    text(
        br"{\rtf1\{A\}\\\~\-\_\endash\emdash\bullet\lquote\rquote\ldblquote\rdblquote}",
        &["{A}\\\u{a0}\u{ad}\u{2011}–—•‘’“”"],
    )
}

#[test]
fn byte_runs_use_document_and_font_codepages_and_restore_on_close() -> Result<()> {
    text(br"{\rtf1\pc\'e0{\pca\'e0}\'e0}", &["αÓα"])?;
    text(br"{\rtf1\mac\'8e}", &["é"])?;
    text(br"{\rtf1\ansi\ansicpg65001\'e4\'b8\'ad}", &["中"])?;
    text(br"{\rtf1\ansi\ansicpg1251\'c0\'ff}", &["Ая"])?;
    text(
        b"{\\rtf1\\ansi\\ansicpg932 \x83\x5c\x81\x7b\x81\x7d\\'83\\'5c}",
        &["ソ＋±ソ"],
    )?;
    let source = concat!(
        r"{\rtf1\ansi\ansicpg1252\deff1",
        r"{\fonttbl{\f1\fnil\fcharset0 A;}{\f2\fnil\fcharset134 \'d6\'d0;}{\f3\fnil\cpg932\fcharset204 B;}}",
        r"\'80{\f2\'d6\'d0\'ce\'c4{\f3\'83\'5c}\'d6\'d0}\'e9}",
    );
    let (model, losses, _) = read(source.as_bytes(), 0..1)?;
    assert!(losses.is_empty());
    assert_eq!(paragraph(&model, 0)?, "€中文ソ中é");
    let formats = model.text_formats(model.order()[0])?;
    let families: Vec<_> = formats
        .iter()
        .map(|run| run.format.font_family.as_deref())
        .collect();
    assert_eq!(
        families,
        [Some("A"), Some("中"), Some("B"), Some("中"), Some("A")]
    );
    assert_eq!(formats[1].bytes, 3..9);
    Ok(())
}

#[test]
fn chunk_boundaries_can_split_escaped_multibyte_characters() -> Result<()> {
    let cases = [
        (932, r"\'83\\", "ソ"),
        (936, r"\'d6\'d0", "中"),
        (54936, r"\'94\'39\'fc\'36", "😀"),
        (65001, r"\'f0\'9f\'98\'80", "😀"),
    ];
    for (page, bytes, expected) in cases {
        for split in 1..=3 {
            let prefix = "A".repeat(BUFFER_BYTES - split);
            let source = format!(r"{{\rtf1\ansi\ansicpg{page}\i {prefix}{bytes}B}}");
            let (model, _, _) = read(source.as_bytes(), 0..1)?;
            let text = paragraph(&model, 0)?;
            assert_eq!(&text[prefix.len()..], format!("{expected}B"));
            let runs = model.text_formats(model.order()[0])?;
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].bytes, 0..text.len());
        }
    }
    Ok(())
}

#[test]
fn unicode_counts_fallback_units_and_selects_unicode_alternate() -> Result<()> {
    text(
        br"{\rtf1\uc2\u20013\'d6\'d0{\uc0\u25991}\u65\bin3 {\}\b B}",
        &["中文AB"],
    )?;
    text(
        br"{\rtf1\u-10179?\u-8704?{\uc0\u55357\u56832}\u67{\i D}\u69\~F}",
        &["😀😀CDEF"],
    )?;
    text(
        br"{\rtf1 A{\upr{B{\b C}}{\*\ud D{\i\u20013?}}}E}",
        &["AD中E"],
    )?;
    text(br"{\rtf1\uc2\u65\'41\{B\u67?{D}E}", &["ABCDE"])
}

#[test]
fn character_and_paragraph_scopes_preserve_utf8_byte_ranges() -> Result<()> {
    let source = br"{\rtf1\ansi\deff0{\fonttbl\f0\fnil A;\f1\fnil B;}{\colortbl;\red7\green8\blue9;}\qc\outlinelevel2\b-1\fs21\cf1 A{\b0\i2\f1\u20013?}B\plain C\par\pard\qr D{\i\u769?}E\par}";
    let (model, losses, total) = read(source, 0..usize::MAX)?;
    assert_eq!(total, 2);
    assert!(losses.is_empty());
    assert_eq!(paragraph(&model, 0)?, "A中BC");
    assert_eq!(paragraph(&model, 1)?, "D\u{301}E");
    let first = model.order()[0];
    let second = model.order()[1];
    assert_eq!(
        model.paragraph_format(first)?,
        ParagraphFormat {
            alignment: Some(Alignment::Center),
            heading_level: NonZeroU32::new(3),
        }
    );
    assert_eq!(
        model.paragraph_format(second)?,
        ParagraphFormat {
            alignment: Some(Alignment::End),
            heading_level: None,
        }
    );
    let base = Format {
        font_family: Some("A".into()),
        ..Format::default()
    };
    let strong = Format {
        bold: Some(true),
        font_size_hundredths_pt: NonZeroU32::new(1050),
        color_rgb: Some([7, 8, 9]),
        ..base.clone()
    };
    let alternate = Format {
        font_family: Some("B".into()),
        italic: Some(true),
        bold: Some(false),
        ..strong.clone()
    };
    assert_eq!(
        model.text_formats(first)?,
        &[
            TextFormat {
                bytes: 0..1,
                format: strong.clone()
            },
            TextFormat {
                bytes: 1..4,
                format: alternate
            },
            TextFormat {
                bytes: 4..5,
                format: strong
            },
            TextFormat {
                bytes: 5..6,
                format: base
            },
        ]
    );
    let runs = model.text_formats(second)?;
    assert_eq!(runs[1].bytes, 1..3);
    assert_eq!(runs[1].format.italic, Some(true));
    Ok(())
}

#[test]
fn scripts_and_highlights_have_independent_scopes() -> Result<()> {
    let source = br"{\rtf1{\colortbl;\red255\green255\blue0;}\highlight1\super A{\sub B}C\nosupersub\highlight0 D\plain E}";
    let (model, losses, _) = read(source, 0..1)?;
    assert!(losses.is_empty());
    assert_eq!(paragraph(&model, 0)?, "ABCDE");
    let runs = model.text_formats(model.order()[0])?;
    assert_eq!(runs.len(), 4);
    for (index, expected) in [
        Script::Superscript,
        Script::Subscript,
        Script::Superscript,
        Script::Baseline,
    ]
    .into_iter()
    .enumerate()
    {
        let run = &runs[index];
        assert_eq!(run.bytes, index..index + 1);
        assert_eq!(run.format.script, Some(expected));
        assert_eq!(
            run.format.highlight_rgb,
            (index < 3).then_some([255, 255, 0])
        );
    }
    Ok(())
}

#[test]
fn destination_ranges_exclude_field_instructions_and_raw_payloads() -> Result<()> {
    let source = br#"{\rtf1 A{\info{\title X}}{\*\xyz X{\bin3 }\{}}{\header X}{\pict\pngblip 00}{\field{\*\fldinst INCLUDETEXT "file:///X"}{\fldrslt {\b B}}}{\object{\*\objdata 00}{\result C}}{\v X}{\deleted X}D\abc E}"#;
    let (model, differences, _) = read(source, 0..1)?;
    assert_eq!(paragraph(&model, 0)?, "ABCDE");
    assert_eq!(
        model.text_formats(model.order()[0])?,
        &[TextFormat {
            bytes: 1..2,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        }]
    );
    let mut names = Vec::new();
    for difference in &differences {
        let ConversionSubject::Markup { part, bytes, name } = &difference.subject else {
            return Err(Error::Unrepresentable);
        };
        assert_eq!(part, "rtf");
        names.push(name.as_str());
        let raw = &source[bytes.clone()];
        match name.as_str() {
            "field" | "object" => {
                assert_eq!(difference.effect, ConversionEffect::Flatten);
                assert_eq!(raw.first(), Some(&b'{'));
                assert_eq!(raw.last(), Some(&b'}'));
            }
            "xyz" => assert_eq!(raw, br"{\*\xyz X{\bin3 }\{}}"),
            "abc" => assert_eq!(raw, br"\abc "),
            _ => assert_eq!(difference.effect, ConversionEffect::Discard),
        }
    }
    assert_eq!(
        names,
        [
            "info", "xyz", "header", "pict", "field", "object", "v", "deleted", "abc"
        ]
    );
    Ok(())
}

#[test]
fn skipped_text_is_recorded_and_skipped_form_is_named() -> Result<()> {
    let source = concat!(
        r"{\rtf1{\header Top\par}{\footer \pard\par}A{\footnote \chftn Note}",
        r"{\shp{\*\shpinst{\shptxt Box\par}}}{\*\annotation Remark}\par}",
    );
    let (model, _, _) = read(source.as_bytes(), 0..1)?;
    assert_eq!(paragraph(&model, 0)?, "A");
    let kinds = model.unread().iter().map(|unread| unread.kind);
    assert_eq!(
        kinds.collect::<Vec<_>>(),
        [UnreadKind::Block, UnreadKind::Note, UnreadKind::TextBox]
    );
    let named = model.diagnostics();
    let named = named.filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption);
    assert_eq!(named.count(), 1);
    Ok(())
}

#[test]
fn nested_visible_results_and_list_prefixes_survive_flattening() -> Result<()> {
    let bytes = concat!(
        r"{\rtf1{\pntext 1.\tab}{\field{\*\fldinst X{\fldrslt X}}",
        r"{\fldrslt A{\field{\*\fldinst X}{\fldrslt B}}C}}",
        r"{\v X\par Y}{\deleted X\par Y}\column D\page E\sect F}",
    );
    let (model, losses, total) = read(bytes.as_bytes(), 0..2)?;
    assert_eq!(total, 2);
    assert_eq!(paragraph(&model, 0)?, "1.\tABC\nD\nE");
    assert_eq!(paragraph(&model, 1)?, "F");
    assert_eq!(
        losses
            .iter()
            .filter(|d| d.effect == ConversionEffect::Flatten)
            .count(),
        6
    );
    let no_result = br"{\rtf1 A{\field{\*\fldinst X}}{\object{\*\objdata 00}}B}";
    let (model, losses, _) = read(no_result, 0..1)?;
    assert_eq!(paragraph(&model, 0)?, "AB");
    assert_eq!(losses.len(), 2);
    assert!(
        losses
            .iter()
            .all(|loss| loss.effect == ConversionEffect::Discard)
    );
    Ok(())
}

#[test]
fn progressive_ranges_do_not_reset_enclosing_styles_or_repeat_losses() -> Result<()> {
    let bytes = br"{\rtf1\deff3{\fonttbl{\f3\fnil\fcharset134 A;}}\qj{\b A\par\'d6\'d0\par C}\par{\*\xyz 1}D}";
    let (all, losses, total) = read(bytes, 0..usize::MAX)?;
    assert_eq!(total, 4);
    assert_eq!(losses.len(), 1);
    let (empty, preview, count) = read(bytes, 0..0)?;
    assert_eq!(count, total);
    assert_eq!(preview, losses);
    assert!(empty.order().is_empty());
    for index in 0..total {
        let (page, changes, count) = read(bytes, index..index + 1)?;
        assert_eq!(count, total);
        assert_eq!(page.order().len(), 1);
        assert_eq!(changes.is_empty(), index != 0);
        assert_eq!(paragraph(&page, 0)?, paragraph(&all, index)?);
        let current = page.order()[0];
        let original = all.order()[index];
        assert_eq!(page.text_formats(current)?, all.text_formats(original)?);
        assert_eq!(
            page.paragraph_format(current)?,
            all.paragraph_format(original)?
        );
    }
    assert_eq!(paragraph(&all, 1)?, "中");
    assert!(read(bytes, total..usize::MAX)?.0.order().is_empty());
    Ok(())
}

#[test]
fn malformed_groups_numbers_encodings_and_destinations_are_errors() {
    let invalid: &[&[u8]] = &[
        b"",
        br"{\rtf}",
        br"{\rtf1",
        br"{\rtf1{A}",
        br"{\rtf1}}",
        br"{\rtf1}A",
        br"{\rtf1{\rtf1}}",
        br"{\rtf1\abcdefghijklmnopqrstuvwxyzaaaaaaa}",
        br"{\rtf1\a2147483648}",
        br"{\rtf1\a-}",
        br"{\rtf1\'ff\'g0}",
        br"{\rtf1\bin-1 A}",
        br"{\rtf1{\*\x\bin99 }}}",
        br"{\rtf1\bin1 }",
        br"{\rtf1\fldinst X}",
        br"{\rtf1\u-10179?}",
        br"{\rtf1\u-8704?}",
        br"{\rtf1\u-10179?\u65?}",
        br"{\rtf1\u65536?}",
        br"{\rtf1\uc-1 A}",
        br"{\rtf1{\upr{A}}}",
        br"{\rtf1{\upr{A}{B}}}",
        br"{\rtf1{\*}}",
        br"{\rtf1\fs0 A}",
        br"{\rtf1\ansicpg936\'d6}",
        br"{\rtf1\ansicpg65001\'ff}",
        br"{\rtf1\'00}",
        br"{\rtf1\'04}",
        br"{\rtf1\u-1?}",
        br"{\rtf1\u-2?}",
        br"{\rtf1{\fonttbl{\f0 A}}}",
        br"{\rtf1{\fonttbl\f1 A;\f1 B;}}",
        br"{\rtf1{\colortbl;\red256;}}",
        br"{\rtf1{\colortbl;\red1}}",
        br"{\rtf1\cf8 A}",
    ];
    for source in invalid {
        assert!(matches!(read(source, 0..0), Err(Error::InvalidPackage)));
    }
    for source in [br"{\rtf2}".as_slice(), br"{\rtf1\ansicpg1234 A}"] {
        assert!(matches!(read(source, 0..1), Err(Error::Unsupported)));
    }
    assert!(matches!(
        read(br"{\rtf1 A\par B\'xx}", 0..1),
        Err(Error::InvalidPackage)
    ));
}

#[test]
fn nested_groups_are_iterative_and_bounded() -> Result<()> {
    for depth in [MAX_DEPTH, MAX_DEPTH + 1] {
        let mut data = br"{\rtf1".to_vec();
        data.extend(std::iter::repeat_n(b'{', depth - 1));
        data.push(b'A');
        data.extend(std::iter::repeat_n(b'}', depth));
        if depth == MAX_DEPTH {
            text(&data, &["A"])?;
        } else {
            assert!(matches!(read(&data, 0..1), Err(Error::Limit)));
        }
    }
    Ok(())
}
