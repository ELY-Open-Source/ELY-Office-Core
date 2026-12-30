use eoc_model::CalculatedValue::Number;
use eoc_table::format::{
    DateSystem::{self, Excel1900, Excel1904},
    FormatError, Locale, NumberFormat, parse_number,
};

type Result<T> = std::result::Result<T, FormatError>;

fn check(code: &str, input: f64, expected: f64) -> Result<()> {
    let format = NumberFormat::parse(code)?;
    let stored = format.stored_value(input)?;
    assert_eq!(
        stored.to_bits(),
        expected.to_bits(),
        "{code} {input} -> {stored}"
    );
    assert_eq!(
        format.stored_value(stored)?.to_bits(),
        expected.to_bits(),
        "{code} {stored}"
    );
    Ok(())
}

#[test]
fn decimal_ties_and_carry_use_the_precision_of_the_mask() -> Result<()> {
    for (code, input, expected) in [
        ("0", 2.5, 3.0),
        ("0", -2.5, -3.0),
        ("0.0", -9.95, -10.0),
        ("0.00", 2.675, 2.68),
        ("0.00", -1.005, -1.01),
        ("0.00", 0.005, 0.01),
        ("0.00", -0.0049, 0.0),
        ("0.0000", 0.00005, 0.0001),
        ("#.##", 0.999, 1.0),
        ("0.0?", 3.456, 3.46),
        ("0.00", 0.1 + 0.2 - 0.3, 0.0),
        ("0.00", -0.0, 0.0),
        ("[$€-407]#,##0.00", -12_345.675, -12_345.68),
    ] {
        check(code, input, expected)?;
    }
    let money = NumberFormat::parse("$0.00")?;
    assert_eq!(money.stored_value(10.005)? * 2., 20.02);
    assert_eq!(money.stored_value(10.005 * 2.)?, 20.01);
    Ok(())
}

#[test]
fn percent_and_thousands_scaling_restore_the_original_units() -> Result<()> {
    for (code, input, expected) in [
        ("0%", 0.125, 0.13),
        ("0.0%", -0.1255, -0.126),
        ("0.00%", 0.01255, 0.0126),
        ("0.0%%", 0.000125, 0.00013),
        (r"0.0\%", 0.125, 0.1),
        (r#"0.0"%""#, 0.125, 0.1),
        ("#,##0", 2_499.9, 2_500.0),
        ("#,##0,", 2_499.9, 2_000.0),
        ("#,##0,", -2_500.0, -3_000.0),
        ("#,##0,.0", 1_250.0, 1_300.0),
        ("#,##0.0,,", 1_234_567_890.0, 1_234_600_000.0),
    ] {
        check(code, input, expected)?;
    }
    let input = parse_number("1.234,567%", Locale::DeDe)?;
    check("[$-407]#,##0.0%", input, 12.346)
}

#[test]
fn scientific_and_engineering_round_the_mantissa_before_restoring_the_exponent() -> Result<()> {
    for (code, input, expected) in [
        ("0.00E+00", 12_345_678_901.0, 12_300_000_000.0),
        ("0.00E+00", -9.999, -10.0),
        ("0.00E-00", 0.009995, 0.01),
        ("0.0E+00", 1.25e-100, 1.3e-100),
        ("##0.0E+0", 12_345.0, 12_300.0),
        ("##0.0E+0", 0.00012345, 0.0001235),
        ("##0.0E+0", 999.95, 1_000.0),
    ] {
        check(code, input, expected)?;
    }
    assert_eq!(
        NumberFormat::parse("0.0E+00")?.stored_value(f64::MAX),
        Err(FormatError::Overflow)
    );
    Ok(())
}

#[test]
fn fractions_store_the_displayed_ratio_including_integer_carry() -> Result<()> {
    for (code, input, expected) in [
        ("# ?/?", 123.456, 123.5),
        ("# ??/??", 123.456, 123.0 + 26.0 / 57.0),
        ("# ???/???", 123.456, 123.456),
        ("# ?/8", -123.456, -123.5),
        ("# ?/16", 123.456, 123.4375),
        ("# ??/100", 123.456, 123.46),
        ("# ?/8", 1.999, 2.0),
        ("?/8", -2.5625, -2.625),
        ("?/8", 0.01, 0.0),
        ("?/?", 1.0 / 3.0, 1.0 / 3.0),
    ] {
        check(code, input, expected)?;
    }
    Ok(())
}

#[test]
fn section_selection_preserves_the_sign_and_excludes_text_and_literal_masks() -> Result<()> {
    let split = r#"0.0;[Red](0.000);"-";"["@"]""#;
    check(split, 12.3456, 12.3)?;
    check(split, -12.3456, -12.346)?;
    check(split, 0., 0.)?;
    let rules = "[Red][<0](0.0%);[>=10]0.00;0.0000;@";
    check(rules, -0.1236, -0.124)?;
    check(rules, 12.3456, 12.35)?;
    check(rules, 1.23456, 1.2346)?;
    assert_eq!(
        NumberFormat::parse("[>2]0;[<0]0")?.stored_value(1.),
        Err(FormatError::NoMatchingSection)
    );
    Ok(())
}

#[test]
fn calendar_precision_keeps_the_civil_day_or_rounds_the_smallest_visible_time_unit() -> Result<()> {
    for (code, input, expected, system, displayed) in [
        ("yyyy-mm-dd", 60.9999, 60., Excel1900, "1900-02-29"),
        ("yyyy-mm-dd", 60.75, 60., Excel1904, "1904-03-01"),
        ("yyyy-mm-dd", -0.25, -1., DateSystem::ODF, "1899-12-29"),
        (
            "yyyy-mm-dd;(yyyy-mm-dd)",
            -60.75,
            -60.,
            Excel1900,
            "(1900-02-29)",
        ),
        ("hh:mm", 1.5 - 29.0 / 86_400.0, 1.5, Excel1900, "12:00"),
        ("[h]:mm", -1.4999, -1.5, DateSystem::ODF, "-36:00"),
        (
            "hh:mm:ss",
            3.5 + 0.6 / 86_400.0,
            3.0 + 43_201.0 / 86_400.0,
            Excel1904,
            "12:00:01",
        ),
        (
            "mm:ss.000",
            1.23456 / 86_400.0,
            1_235.0 / 86_400_000.0,
            Excel1900,
            "00:01.235",
        ),
        (
            "yyyy-mm-dd hh:mm:ss.000",
            60. + 86_399.999_9 / 86_400.,
            61.,
            Excel1900,
            "1900-03-01 00:00:00.000",
        ),
    ] {
        check(code, input, expected)?;
        let format = NumberFormat::parse(code)?;
        for serial in [input, format.stored_value(input)?] {
            assert_eq!(
                format.render(&Number(serial), Locale::EnUs, system)?.text,
                displayed,
                "{code} {serial}"
            );
        }
    }
    Ok(())
}

#[test]
fn unquantized_values_retain_their_bits_and_nonfinite_inputs_are_not_stored() -> Result<()> {
    let extra = f64::from_bits(1.0_f64.to_bits() + 1);
    for code in ["", "General", "@", ";;;", r#""-""#, "0.00;"] {
        check(code, -extra, -extra)?;
    }
    check("0.00000000000000", 1.23456789012345, 1.23456789012345)?;
    let entered = parse_number("1234567.890123456", Locale::EnUs)?;
    assert_eq!(entered, 1_234_567.890_123_45);
    check("0.000000000", entered, entered)?;
    let raw = 1_234_567_890_123_456.0;
    check("General", raw, raw)?;
    check("##0.00", raw, 1_234_567_890_123_460.0)?;
    check(
        "##0.00",
        parse_number("1234567890123456", Locale::EnUs)?,
        1_234_567_890_123_450.0,
    )?;
    for code in ["General", "0.00", "0%", "# ?/?", "hh:mm:ss"] {
        let format = NumberFormat::parse(code)?;
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(format.stored_value(value), Err(FormatError::Overflow));
        }
    }
    Ok(())
}
