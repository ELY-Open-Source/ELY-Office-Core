use super::*;
use crate::{FileFormat, Input, OdfVersion, odf};

mod epoch;

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn source(version: OdfVersion, prefix: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Table, version)?;
    let xml = parts.text(CONTENT)?.replace(
        "<office:spreadsheet>",
        &format!("<office:spreadsheet>{prefix}"),
    );
    parts.set(CONTENT, xml)?;
    Ok(parts)
}

fn settings(parts: &Parts) -> Result<CalculationSettings> {
    read(parse(parts.text(CONTENT)?)?.root_element())
}

fn defaults() -> CalculationSettings {
    CalculationSettings {
        date_system: DateSystem::ODF,
        ..CalculationSettings::default()
    }
}

fn changed() -> CalculationSettings {
    CalculationSettings {
        date_system: DateSystem::Odf {
            year: 1904,
            month: 1,
            day: 1,
        },
        iterate: true,
        iterate_count: 37,
        iterate_delta: 0.000_25,
        full_precision: false,
        ..defaults()
    }
}

#[test]
fn ods_packages_follow_declaration_order_and_round_trip_all_calculation_attributes() -> Result<()> {
    let leading = "<table:tracked-changes/><text:variable-decls/>";
    let trailing = "<table:content-validations/><table:label-ranges/>";
    for version in VERSIONS {
        let mut parts = source(version, &format!("{leading}{trailing}"))?;
        let before = parts.text(CONTENT)?.to_owned();
        let original = settings(&parts)?;
        assert_eq!(original, defaults());
        assert_eq!(original.iterate_count, 100);
        assert_eq!(original.iterate_delta, 0.001);
        assert!(!original.iterate && original.full_precision);
        write(&mut parts, original)?;
        assert_eq!(parts.text(CONTENT)?, before);

        write(&mut parts, changed())?;
        let mut reopened = Parts::read(&parts.encode()?)?;
        assert_eq!(
            odf::inspect(&reopened)?.0,
            Input::Document(FileFormat::Ods(version))
        );
        assert_eq!(settings(&reopened)?, changed());
        let xml = reopened.text(CONTENT)?.to_owned();
        let tree = parse(&xml)?;
        let book = spreadsheet(tree.root_element())?;
        let block = child(book, "calculation-settings")?.unwrap();
        let date = child(block, "null-date")?.unwrap();
        let iteration = child(block, "iteration")?.unwrap();
        assert!(date.range().end <= iteration.range().start);
        assert!(xml[..block.range().start].ends_with(leading));
        assert!(xml[block.range().end..].starts_with(trailing));
        assert_eq!(xml.replace(&xml[block.range()], ""), before);
        assert_eq!(date.attribute((TABLE, "date-value")), Some("1904-01-01"));
        assert_eq!(iteration.attribute((TABLE, "status")), Some("enable"));
        assert_eq!(iteration.attribute((TABLE, "steps")), Some("37"));
        assert_eq!(
            iteration.attribute((TABLE, "maximum-difference")),
            Some("0.00025")
        );
        assert_eq!(block.attribute((TABLE, "precision-as-shown")), Some("true"));
        write(&mut reopened, changed())?;
        assert_eq!(reopened.text(CONTENT)?, xml);
        write(&mut reopened, original)?;
        assert_eq!(settings(&Parts::read(&reopened.encode()?)?)?, original);
    }
    Ok(())
}

#[test]
fn only_explicitly_changed_values_replace_source_bytes() -> Result<()> {
    let fragment = format!(
        r#"<c:calculation-settings xmlns:c="{TABLE}" xmlns:x="urn:test" c:precision-as-shown='true'
        c:use-regular-expressions="false" c:use-wildcards="true" c:case-sensitive='false' c:null-year="1930" x:id="7">
        <c:null-date c:value-type='date' c:date-value='1904-01-01' x:x="8"/>
        <!--7--><x:iteration x:steps="99"/>
        <c:iteration c:status='enable' c:steps="+037" c:maximum-difference="2.50E-4" x:data="&#x37;"/>
        </c:calculation-settings>"#
    );
    let mut parts = source(OdfVersion::V1_4Extended, &fragment)?;
    let original = parts.text(CONTENT)?.to_owned();
    assert_eq!(settings(&parts)?, changed());
    write(&mut parts, changed())?;
    assert_eq!(parts.text(CONTENT)?, original);
    let new = CalculationSettings {
        date_system: DateSystem::Odf {
            year: 2000,
            month: 2,
            day: 29,
        },
        full_precision: true,
        iterate: false,
        ..changed()
    };
    write(&mut parts, new)?;
    let expected = original
        .replace("1904-01-01", "2000-02-29")
        .replace("precision-as-shown='true'", "precision-as-shown='false'")
        .replace("status='enable'", "status='disable'");
    assert_eq!(parts.text(CONTENT)?, expected);
    assert_eq!(settings(&parts)?, new);
    let disabled = CalculationSettings {
        iterate_count: 40,
        iterate_delta: 0.,
        ..new
    };
    write(&mut parts, disabled)?;
    assert_eq!(
        parts.text(CONTENT)?,
        expected.replace("+037", "40").replace("2.50E-4", "0")
    );
    assert_eq!(settings(&parts)?, disabled);
    Ok(())
}

#[test]
fn omitted_children_and_local_namespace_rebindings_do_not_change_foreign_values() -> Result<()> {
    for inner in [
        "/>",
        "><iteration t:status='EOC'/></calculation-settings>",
        "><null-date/><iteration/></calculation-settings>",
    ] {
        let fragment = format!(
            r#"<calculation-settings xmlns="{TABLE}" xmlns:table="urn:1" xmlns:t="urn:2" xmlns:t1="urn:3" t:precision-as-shown="EOC"{inner}"#
        );
        let mut parts = source(OdfVersion::V1_4Extended, &fragment)?;
        assert_eq!(settings(&parts)?, defaults());
        write(&mut parts, changed())?;
        let xml = parts.text(CONTENT)?;
        let tree = parse(xml)?;
        let block = child(spreadsheet(tree.root_element())?, "calculation-settings")?.unwrap();
        assert_eq!(
            block.attribute(("urn:2", "precision-as-shown")),
            Some("EOC")
        );
        let date = child(block, "null-date")?.unwrap();
        let iteration = child(block, "iteration")?.unwrap();
        assert!(date.range().end <= iteration.range().start);
        if inner.contains("t:status") {
            assert_eq!(iteration.attribute(("urn:2", "status")), Some("EOC"));
        }
        assert_eq!(settings(&parts)?, changed());
    }
    Ok(())
}

#[test]
fn malformed_dates_duplicate_elements_invalid_flags_and_iteration_numbers_are_rejected()
-> Result<()> {
    for fragment in [
        "<table:calculation-settings/><table:calculation-settings/>",
        "<table:calculation-settings table:precision-as-shown='1'/>",
        "<table:calculation-settings table:null-year='0'/>",
        "<table:calculation-settings table:use-wildcards='true' table:use-regular-expressions='true'/>",
    ] {
        assert_eq!(
            settings(&source(OdfVersion::V1_4, fragment)?),
            Err(Error::InvalidXml)
        );
    }
    for inner in [
        "<table:null-date/><table:null-date/>",
        "<table:null-date table:date-value='1900-02-29'/>",
        "<table:null-date table:value-type='float'/>",
        "<table:iteration/><table:iteration/>",
        "<table:iteration/><table:null-date/>",
        "<table:iteration table:status='true'/>",
        "<table:iteration table:steps='0'/>",
        "<table:iteration table:steps='4294967296'/>",
        "<table:iteration table:steps='1.5'/>",
        "<table:iteration table:maximum-difference='-1'/>",
        "<table:iteration table:maximum-difference='NaN'/>",
        "<table:iteration table:maximum-difference='1e500'/>",
    ] {
        let fragment = format!("<table:calculation-settings>{inner}</table:calculation-settings>");
        let mut parts = source(OdfVersion::V1_3, &fragment)?;
        let xml = parts.text(CONTENT)?.to_owned();
        assert_eq!(settings(&parts), Err(Error::InvalidXml), "{inner}");
        assert_eq!(write(&mut parts, changed()), Err(Error::InvalidXml));
        assert_eq!(parts.text(CONTENT)?, xml);
    }
    Ok(())
}

#[test]
fn unrepresentable_excel_options_and_invalid_numeric_settings_leave_the_package_intact()
-> Result<()> {
    let mut parts = source(OdfVersion::V1_2, "<table:calculation-settings/>")?;
    let before = parts.text(CONTENT)?.to_owned();
    for invalid in [
        CalculationSettings {
            mode: CalculationMode::Manual,
            ..changed()
        },
        CalculationSettings {
            mode: CalculationMode::AutomaticExceptTables,
            ..changed()
        },
        CalculationSettings {
            calc_on_save: false,
            ..changed()
        },
        CalculationSettings {
            full_calc_on_load: true,
            ..changed()
        },
        CalculationSettings {
            force_full_calc: true,
            ..changed()
        },
        CalculationSettings {
            calc_id: Some(0),
            ..changed()
        },
        CalculationSettings {
            date_system: DateSystem::Excel1900,
            ..changed()
        },
        CalculationSettings {
            date_system: DateSystem::Excel1904,
            ..changed()
        },
        CalculationSettings {
            iterate_count: 0,
            ..changed()
        },
        CalculationSettings {
            iterate_delta: f64::INFINITY,
            ..changed()
        },
        CalculationSettings {
            iterate_delta: -0.001,
            ..changed()
        },
    ] {
        assert_eq!(write(&mut parts, invalid), Err(Error::Unrepresentable));
        assert_eq!(parts.text(CONTENT)?, before);
    }
    Ok(())
}
