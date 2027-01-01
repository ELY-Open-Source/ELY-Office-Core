use eoc_model::CalculatedValue::{self, Blank, Boolean, Error, Number, Text};
use eoc_table::format::{
    DateSystem::{self, Excel1900, Excel1904},
    FormatColor, FormatError, Locale, NumberFormat, ValueKind, display, general, number_text,
    parse_number,
};

type Result<T> = std::result::Result<T, FormatError>;

fn en(value: f64, code: &str) -> Result<String> {
    display(&Number(value), code, Locale::EnUs, Excel1900)
}

fn check(value: CalculatedValue, code: &str, kind: ValueKind, expected: &str) -> Result<()> {
    let output = NumberFormat::parse(code)?.render(&value, Locale::EnUs, Excel1900)?;
    assert_eq!(output.kind, kind);
    assert_eq!(output.text, expected);
    Ok(())
}

#[test]
fn storage_kind_precedes_number_format_and_text_is_never_parsed() -> Result<()> {
    let code = r#"0.00;[Red](0.00);"-";"[" @ "]""#;
    check(Blank, code, ValueKind::Blank, "")?;
    check(Text(String::new()), code, ValueKind::Text, "[  ]")?;
    check(
        Text("00012345678901234567890".into()),
        code,
        ValueKind::Text,
        "[ 00012345678901234567890 ]",
    )?;
    check(Number(-0.0), code, ValueKind::Number, "-")?;
    check(Number(0.0), code, ValueKind::Number, "-")?;
    check(Number(-1.25), code, ValueKind::Number, "(1.25)")?;
    check(Boolean(true), code, ValueKind::Boolean, "TRUE")?;
    check(Error("#N/A".into()), code, ValueKind::Error, "#N/A")?;
    check(Text("02".into()), "0.00", ValueKind::Text, "02")?;
    check(Text("02".into()), r#""A;"@\;@"#, ValueKind::Text, "A;02;02")?;
    check(Text("02".into()), ";;;", ValueKind::Text, "")?;
    check(Number(1.0), "@", ValueKind::Number, "1")?;
    assert_eq!(en(0., ";;")?, "");
    assert_eq!(en(0., "0.00;(0.00)")?, "0.00");
    assert_eq!(en(-2., "0.0")?, "-2.0");
    assert_eq!(en(-2., "0.0;")?, "");
    Ok(())
}

#[test]
fn locale_numeric_entry_is_distinct_from_rounded_display() -> Result<()> {
    assert_eq!(
        parse_number(" -1.234.567,890 % ", Locale::DeDe)?,
        -12345.6789
    );
    assert_eq!(parse_number("1\u{202f}234,5E-2", Locale::FrFr)?, 12.345);
    assert_eq!(parse_number("1,23,45,678.90", Locale::EnIn)?, 12_345_678.9);
    assert_eq!(parse_number("2.5e-1%", Locale::EnUs)?, 0.0025);
    assert_eq!(
        parse_number("0001234567890123456789", Locale::EnUs)?,
        1_234_567_890_123_450_000.0
    );
    assert_eq!(
        parse_number(".00000001234567890123459", Locale::EnUs)?,
        0.0000000123456789012345
    );
    assert_eq!(parse_number("1E-310", Locale::EnUs)?, 0.0);
    assert_eq!(
        parse_number("1E9999999999", Locale::EnUs),
        Err(FormatError::Overflow)
    );
    for bad in [
        "", ",3", ".", "+", "1.2.3", "1e", "1e++5", "1,23", "1,23,456", "1.5%", "NaN", "1 2",
    ] {
        let locale = if bad == "1.5%" {
            Locale::DeDe
        } else {
            Locale::EnUs
        };
        assert_eq!(
            parse_number(bad, locale),
            Err(FormatError::InvalidNumber),
            "{bad}"
        );
    }
    for (value, expected) in [
        (0.0, "0"),
        (-0.0, "0"),
        (1.0e-10, "1E-10"),
        (1.0e-9, "0.000000001"),
        (12345678901., "12345678901"),
        (123456789012., "1.23457E+11"),
        (0.1 + 0.2, "0.3"),
        (1. / 3., "0.333333333"),
        (-1. / 30000., "-3.33333E-05"),
        (99999999999.5, "1E+11"),
        (123456.7890123, "123456.789"),
        (1.23456789e-100, "1.2346E-100"),
    ] {
        assert_eq!(general(value, Locale::EnUs)?, expected);
    }
    for (value, expected) in [
        (1.0e-10, "0.0000000001"),
        (1.5e15, "1500000000000000"),
        (1.0e20, "1E+20"),
        (0.000012345, "0.000012345"),
        (123456789012., "123456789012"),
        (-1.7328937765986363e-6, "-1.73289377659864E-06"),
        (171544079674654.56, "171544079674655"),
        (0.1 + 0.2, "0.3"),
    ] {
        assert_eq!(number_text(value, Locale::EnUs)?, expected);
    }
    assert_eq!(
        general(f64::INFINITY, Locale::EnUs),
        Err(FormatError::Overflow)
    );
    assert_eq!(general(f64::NAN, Locale::EnUs), Err(FormatError::Overflow));
    assert_eq!(general(12.5, Locale::DeDe)?, "12,5");
    Ok(())
}

#[test]
fn invariant_masks_handle_scaling_percent_integer_padding_and_half_ties() -> Result<()> {
    for (code, value, expected) in [
        ("0.00", 2.675, "2.68"),
        ("0.00", -1.005, "-1.01"),
        ("0.00", 0.005, "0.01"),
        ("0.00", 0.0005, "0.00"),
        ("0.00", 9.999, "10.00"),
        ("0.00%", 0.01255, "1.26%"),
        ("0.0%%", 0.0002, "2.0%%"),
        (r"0.0\%", 0.125, "0.1%"),
        ("#,##0.00", 999.999, "1,000.00"),
        ("#,##0.0,,", 1234567890., "1,234.6"),
        ("#,##0,.0", 1200., "1.2"),
        ("#.##", 0.9, ".9"),
        ("0.0?", 8.9, "8.9 "),
        ("000-00-0000", 123456., "000-12-3456"),
        ("000-00-0000", 1234567890., "1234-56-7890"),
        ("##0.00", 1234567890123456., "1234567890123460.00"),
        ("0.0", 0.1 + 0.2 - 0.3, "0.0"),
        ("0.0.0", 0.4, "0.4.0"),
        ("0.00", -0.004, "0.00"),
        ("##0.0E+0", 0., "000.0E+0"),
        ("0??", 1., "0 1"),
        ("q0", -5., "-q5"),
        ("0.00E+00", 12345678901., "1.23E+10"),
        ("0.00E+00", 9.999, "1.00E+01"),
        ("0.00E-00", 0.02, "2.00E-02"),
        ("0.00E-00", 100., "1.00E02"),
        ("##0.0E+0", 12345., "12.3E+3"),
        ("##0.0E+0", 0.00012, "120.0E-6"),
        ("0.0E+00", f64::MIN_POSITIVE, "2.2E-308"),
        ("0.0E+00", f64::MAX, "1.8E+308"),
    ] {
        assert_eq!(en(value, code)?, expected, "{code} {value}");
    }
    Ok(())
}

#[test]
fn explicit_section_locales_and_conditions_are_independent_of_the_host_default() -> Result<()> {
    let format = NumberFormat::parse("[$-407]0;[$-en-GH]0;0;@")?;
    assert_eq!(format.locale(0), Some(Locale::DeDe));
    assert_eq!(format.locale(1), Some(Locale::EnGh));
    assert_eq!(format.locale(2), None);
    assert_eq!(format.locale(3), None);
    assert_eq!(format.locale(4), None);
    assert!(!format.has_conditions());
    assert_eq!(Locale::from_tag("zh-Hans-CN")?.tag(), "zh-CN");
    for locale in [Locale::DeDe, Locale::EnGh, Locale::ZhHk, Locale::FrCa] {
        assert_eq!(Locale::from_tag(locale.tag())?, locale);
    }
    let code = NumberFormat::parse("[>=1][$-fr-FR]0.0;0.00")?;
    assert!(code.has_conditions());
    assert_eq!(code.locale(0), Some(Locale::FrFr));
    assert_eq!(code.locale(1), None);
    assert_eq!(
        code.render(&Number(1.5), Locale::EnUs, Excel1900)?.text,
        "1.5"
    );
    assert_eq!(
        code.render(&Number(0.5), Locale::EnUs, Excel1900)?.text,
        "0.50"
    );
    Ok(())
}

#[test]
fn currencies_regional_grouping_and_embedded_locale_identifiers() -> Result<()> {
    for (tag, expected) in [
        ("zh-Hans-CN", "¥1,234,567.89"),
        ("en-GB", "£1,234,567.89"),
        ("EN-in", "₹12,34,567.89"),
        ("en-ZA", "R1\u{a0}234\u{a0}567,89"),
        ("ja-JP", "￥1,234,568"),
        ("de-DE", "1.234.567,89\u{a0}€"),
        ("de-CH", "CHF\u{a0}1’234’567.89"),
        ("fr-FR", "1\u{202f}234\u{202f}567,89\u{a0}€"),
        ("pt-BR", "R$\u{a0}1.234.567,89"),
    ] {
        let locale = Locale::from_tag(tag)?;
        let value = Number(1234567.89);
        assert_eq!(
            display(&value, &locale.currency_format(), locale, Excel1900)?,
            expected
        );
        let number = display(&value, "#,##0.00", locale, Excel1900)?;
        assert_eq!(parse_number(&number, locale)?, 1234567.89);
    }
    assert_eq!(en(1234.5, "[$€-407]#,##0.00")?, "€1,234.50");
    assert_eq!(en(1234.5, "[$-fr-FR]#,##0.00")?, "1,234.50");
    assert_eq!(
        display(&Number(1234.5), "[$-409]#,##0.00", Locale::DeDe, Excel1900)?,
        "1.234,50"
    );
    assert_eq!(en(1234.5, "[$¥-0804]#,##0.00")?, "¥1,234.50");
    assert_eq!(Locale::from_tag("en"), Err(FormatError::UnsupportedLocale));
    assert_eq!(en(1., "[$-ffff]0"), Err(FormatError::UnsupportedLocale));
    Ok(())
}

#[test]
fn fractions_follow_bounded_convergents_and_keep_fixed_denominators() -> Result<()> {
    for (code, value, expected) in [
        ("# ?/?", 123.456, "123 1/2"),
        ("# ??/??", 123.456, "123 26/57"),
        ("# ???/???", 123.456, "123  57/125"),
        ("# ?/8", 123.456, "123 4/8"),
        ("# ?/16", 123.456, "123 7/16"),
        ("# ??/100", 123.456, "123 46/100"),
        ("??/??", 1.5, " 3/2 "),
        ("# ?/?", -1.5, "-1 1/2"),
        ("# ?/8", 1.999, "2    "),
        ("# ?/?", 0., "0    "),
        ("0 0/8", 0.25, "0 2/8"),
        ("?/8", 2.5, "20/8"),
        ("# ?/?", 1.0 / 3., " 1/3"),
    ] {
        assert_eq!(en(value, code)?, expected, "{code} {value}");
    }
    Ok(())
}

#[test]
fn colors_conditions_literals_and_fill_use_byte_offsets_and_measured_width() -> Result<()> {
    let code = r#"[Red][<0](0.0);[Color12][>=10]"€;"0.00;0;@"#;
    let mask = NumberFormat::parse(code)?;
    let render = |n| mask.render(&Number(n), Locale::EnUs, Excel1900);
    let negative = render(-2.)?;
    assert_eq!(negative.color, Some(FormatColor::Red));
    assert_eq!(negative.text, "(2.0)");
    let large = render(10.)?;
    assert_eq!(large.color, Some(FormatColor::Indexed(12)));
    assert_eq!(large.text, "€;10.00");
    assert_eq!(render(2.)?.text, "2");
    assert_eq!(en(1., "[>2]0;[<0]0"), Err(FormatError::NoMatchingSection));
    let format = NumberFormat::parse(r#""€"*·0_)"#)?;
    let value = Number(3.);
    let raw = format.render(&value, Locale::EnUs, Excel1900)?;
    assert_eq!(raw.text, "€3 ");
    assert_eq!(raw.fill, Some((3, '·')));
    assert_eq!(raw.padding, [(4, ')')]);
    let measure = |s: &str| {
        s.chars()
            .map(|c| match c {
                '€' | ')' => 3_i64,
                '·' => 2,
                _ => 1,
            })
            .sum()
    };
    let fitted = format.render_with_width(&value, Locale::EnUs, Excel1900, 14, measure)?;
    assert_eq!(fitted.text, "€···3 ");
    assert_eq!(fitted.padding, [(10, ')')]);
    assert_eq!(fitted.fill, None);
    assert_eq!(
        format.render_with_width(&value, Locale::EnUs, Excel1900, 4, measure)?,
        raw_without_fill(raw)
    );
    assert_eq!(
        format.render_with_width(&value, Locale::EnUs, Excel1900, i64::MAX, measure),
        Err(FormatError::Limit)
    );
    Ok(())
}

fn raw_without_fill(mut value: eoc_table::format::Formatted) -> eoc_table::format::Formatted {
    value.fill = None;
    value
}

#[test]
fn malformed_codes_do_not_fall_back_to_unformatted_content() {
    for code in [
        r#""0"#,
        "0\\",
        "0_",
        "0*",
        "[red",
        "[Color57]0",
        "0E+",
        "0E+0E+0",
        "# ?/",
        "0/1.5",
        "0;0;0;0",
        "0;0;0;@;@",
        "@;0",
        "0;0;[>1]0",
        "[h]:mm:hh",
        "yyyy-mm-dd [h]:mm",
        "[m]:mm",
        "[m]:[s]",
        "yyyy-mm-dd hh:mm:ss.0000",
        "0.0 yyyy",
        "0\0",
        "0[$-409][$-409]",
    ] {
        assert!(NumberFormat::parse(code).is_err(), "{code}");
    }
    assert!(matches!(
        NumberFormat::parse(&"0".repeat(255)),
        Err(FormatError::Limit)
    ));
}

// Answers of Excel 16.0.20625 to TEXT.
#[test]
fn unusual_codes_that_excel_accepts_show_the_same_text() -> Result<()> {
    for (value, code, expected) in [
        (-2.345678, "[<=]0", "-2"),
        (1234.56789, "[<=]0", "1234.56789"),
        (-2.345678, "[>=]0.0", "2.345678"),
        (-2.345678, "[<]0", "2"),
        (-7.25, "[>-5]0.0", "7.25"),
        (-3., "[<100]0", "-3"),
        (-7.25, "[>100]0.0;0", "-7"),
        (-0.5, "[<-5]0.0;0", "1"),
        (-7.25, "[=-3]0.0;0", "-7"),
        (-3., "[=-3]0.0;0", "3.0"),
        (-3., "[<>-3]0.0;0", "3"),
        (-3., r#"[>100]0.0;0;"z""#, "3"),
        (0., r#"[>100]0.0;0;"z""#, "z"),
        (-0.5, "[<-5]0.0;[<-2]0.00;0", "-1"),
        (-0.5, "[>=0]0;[<-5]0.0;0.00", "-0.50"),
        (1234.56789, "0*.*.", "1235"),
        (1234.56789, "[h]:hh", "29629:29629"),
        (-7.25, "[hh]:hh", "-174:174"),
        (1234.56789, "[h]:h:mm", "29629:29629:37"),
        (-0.5, "[s] s", "-43200 43200"),
        (-2.345678, "# ?/??????????", "-2 172839/500000    "),
        (0.000012345, "0/##########", "123/9963548"),
        (1. / 10_000_019., "?/????????", "0/1       "),
    ] {
        assert_eq!(en(value, code)?, expected, "{value} {code}");
    }
    Ok(())
}

#[test]
fn calendar_traits_match_microsoft_examples_and_odf_epochs_without_conflation() -> Result<()> {
    assert_eq!(Excel1900.date(40729)?, (2011, 7, 5));
    assert_eq!(Excel1904.date(39267)?, (2011, 7, 5));
    assert_eq!(Excel1900.convert(40729.25, Excel1904)?, 39267.25);
    assert_eq!(Excel1904.convert(39267.25, Excel1900)?, 40729.25);
    assert_eq!(Excel1900.date(0)?, (1900, 1, 0));
    assert_eq!(Excel1904.date(0)?, (1904, 1, 1));
    assert_eq!(DateSystem::ODF.date(0)?, (1899, 12, 30));
    assert_eq!(DateSystem::ODF.date(60)?, (1900, 2, 28));
    assert_eq!(Excel1900.convert(59.5, DateSystem::ODF)?, 60.5);
    assert_eq!(
        Excel1900.convert(60.5, DateSystem::ODF),
        Err(FormatError::InvalidDate)
    );
    assert_eq!(Excel1900.convert(61., DateSystem::ODF)?, 61.);
    assert_eq!(Excel1900.serial(1900, 2, 29)?, 60);
    assert_eq!(Excel1904.serial(1900, 2, 29), Err(FormatError::InvalidDate));
    let custom = DateSystem::Odf {
        year: 2000,
        month: 3,
        day: 1,
    };
    assert_eq!(custom.date(-1)?, (2000, 2, 29));
    assert_eq!(custom.serial(2100, 2, 29), Err(FormatError::InvalidDate));
    assert_eq!(custom.date(i64::MAX), Err(FormatError::InvalidDate));
    for system in [Excel1900, Excel1904, DateSystem::ODF, custom] {
        for day in [-1, 0, 1, 58, 59, 60, 61, 365, 1462, 100_000] {
            let (year, month, date) = system.date(day)?;
            assert_eq!(system.serial(year, month, date)?, day);
        }
        assert_eq!(system.date(system.serial(9999, 12, 31)?)?, (9999, 12, 31));
        assert_eq!(
            system.date(system.serial(9999, 12, 31)? + 1),
            Err(FormatError::InvalidDate)
        );
    }
    Ok(())
}

#[test]
fn calendar_labels_minute_context_elapsed_time_and_fractional_carry() -> Result<()> {
    for (serial, code, expected) in [
        (59., "yyyy-mm-dd", "1900-02-28"),
        (60., "yyyy-mm-dd ddd", "1900-02-29 Wed"),
        (61., "yyyy-mm-dd dddd", "1900-03-01 Thursday"),
        (40729.5, "d mmm yyyy h:mm AM/PM", "5 Jul 2011 12:00 PM"),
        (40729.0, "[$-804]mmmm dddd", "七月 星期二"),
        (40729.0, "[$-407]dd.mm.yyyy", "05.07.2011"),
        (40729.0, "[$-40c]d mmmm yyyy", "5 juillet 2011"),
        (0., "h:mm a/p", "12:00 a"),
        (1.5, "[h]:mm:ss", "36:00:00"),
        (1.5, "[m]:ss", "2160:00"),
        (1.5, "[s]", "129600"),
        (1.23456 / 86400., "mm:ss.000", "00:01.235"),
        (1.23456 / 86400., "[$-407]mm:ss.00", "00:01.23"),
        (
            60. + 86399.9999 / 86400.,
            "yyyy-mm-dd hh:mm:ss.000",
            "1900-03-01 00:00:00.000",
        ),
        (60.9999, "yyyy-mm-dd", "1900-02-29"),
    ] {
        assert_eq!(en(serial, code)?, expected);
    }
    assert_eq!(en(-1., "yyyy-mm-dd"), Err(FormatError::InvalidDate));
    assert_eq!(
        display(
            &Number(-0.25),
            "yyyy-mm-dd hh:mm",
            Locale::EnUs,
            DateSystem::ODF
        )?,
        "1899-12-29 18:00"
    );
    assert_eq!(
        display(&Number(-1.5), "[h]:mm", Locale::EnUs, DateSystem::ODF)?,
        "-36:00"
    );
    Ok(())
}
