use super::*;
use crate::{Conformance, DocumentApp, opc};

const MAIN: &str = "xl/workbook.xml";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn fixture(class: Conformance, before: &str, after: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    let xml = parts
        .text(MAIN)?
        .replace("<sheets>", &format!("{before}<sheets>"))
        .replace("</sheets>", &format!("</sheets>{after}"));
    parts.set(MAIN, xml)?;
    Ok(parts)
}

fn settings(parts: &Parts) -> Result<CalculationSettings> {
    read(&Opc::open(parts)?)
}

#[test]
fn missing_settings_and_explicit_defaults_do_not_touch_the_workbook() -> Result<()> {
    let defaults = CalculationSettings {
        date_system: DateSystem::Excel1900,
        mode: CalculationMode::Automatic,
        calc_on_save: true,
        full_calc_on_load: false,
        force_full_calc: false,
        calc_id: None,
        iterate: false,
        iterate_count: 100,
        iterate_delta: 0.001,
        full_precision: true,
        whole_characters: false,
    };
    assert_eq!(CalculationSettings::default(), defaults);
    for class in CLASSES {
        for (before, after) in [
            ("", ""),
            ("<workbookPr/>", "<calcPr/>"),
            (
                r#"<workbookPr date1904="false" dateCompatibility="true"/>"#,
                r#"<calcPr calcMode='auto' fullCalcOnLoad='0' forceFullCalc="false" calcOnSave="true"
                    iterate='0' iterateCount=' 00100 ' iterateDelta='1.000E-3' fullPrecision='1'/>"#,
            ),
        ] {
            let mut parts = fixture(class, before, after)?;
            let source = parts.clone();
            assert_eq!(settings(&parts)?, defaults);
            write(&mut parts, defaults)?;
            assert!(source.unchanged(&parts, MAIN));
        }
    }
    Ok(())
}

#[test]
fn missing_elements_follow_the_workbook_sequence_and_all_fields_round_trip() -> Result<()> {
    let expected = CalculationSettings {
        date_system: DateSystem::Excel1904,
        mode: CalculationMode::AutomaticExceptTables,
        calc_on_save: false,
        full_calc_on_load: true,
        force_full_calc: true,
        calc_id: Some(0),
        iterate: true,
        iterate_count: 37,
        iterate_delta: 0.000_000_125,
        full_precision: false,
        whole_characters: true,
    };
    for class in CLASSES {
        let mut parts = fixture(
            class,
            r#"<fileVersion appName="xl" lastEdited="7" lowestEdited="7"/><fileSharing/><workbookProtection/><bookViews><workbookView/></bookViews>"#,
            r#"<definedNames><definedName name="EOC">1</definedName></definedNames><extLst/>"#,
        )?;
        let source = parts.clone();
        write(&mut parts, expected)?;
        for name in source.names().filter(|name| *name != MAIN) {
            assert!(source.unchanged(&parts, name), "{name}");
        }
        let opened = Parts::read(&parts.encode()?)?;
        assert_eq!(settings(&opened)?, expected);
        let doc = xml::parse(opened.text(MAIN)?)?;
        let workbook = doc.root_element();
        assert!(
            workbook
                .children()
                .filter(Node::is_element)
                .map(|n| n.tag_name().name())
                .eq([
                    "fileVersion",
                    "fileSharing",
                    "workbookPr",
                    "workbookProtection",
                    "bookViews",
                    "sheets",
                    "definedNames",
                    "calcPr",
                    "extLst",
                ])
        );
        let properties = child(workbook, "workbookPr")?.unwrap();
        assert_eq!(properties.attribute("date1904"), Some("1"));
        let calc = child(workbook, "calcPr")?.unwrap();
        for (key, value) in [
            ("calcId", "0"),
            ("calcMode", "autoNoTable"),
            ("fullCalcOnLoad", "1"),
            ("forceFullCalc", "1"),
            ("calcOnSave", "0"),
            ("iterate", "1"),
            ("iterateCount", "37"),
            ("fullPrecision", "0"),
        ] {
            assert_eq!(calc.attribute(key), Some(value), "{key}");
        }
        assert_eq!(
            xml::finite_number(calc.attribute("iterateDelta").unwrap())?,
            expected.iterate_delta
        );

        write(&mut parts, CalculationSettings::default())?;
        assert_eq!(settings(&parts)?, CalculationSettings::default());
        let xml = parts.text(MAIN)?;
        assert!(!xml.contains("calcId"));
        assert!(xml.contains(r#"calcMode="auto""#));
        assert!(xml.contains(r#"date1904="0""#));
    }
    Ok(())
}

#[test]
fn individual_edits_preserve_prefixes_unknown_attributes_and_lexical_values() -> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let mut parts = fixture(
            class,
            &format!(
                r#"<s:workbookPr xmlns:s="{ns}" xmlns:x="urn:eoc" x:date1904='1' date1904='true' codeName="EOC"/>"#
            ),
            &format!(
                r#"<s:calcPr xmlns:s="{ns}" xmlns:x="urn:eoc" x:calcId='9' calcId='00017'
                calcMode='autoNoTable' refMode='R1C1' calcCompleted="0" concurrentCalc='0' concurrentManualCount='0004'
                iterate='true' iterateCount='+003' iterateDelta='2.50E-04' fullPrecision='false'/>
                <!-- 1 --><extLst><ext uri="urn:eoc"><x:calcPr xmlns:x="urn:eoc" calcMode='3'/></ext></extLst>"#
            ),
        )?;
        let original = parts.text(MAIN)?.to_owned();
        let current = settings(&parts)?;
        assert_eq!(
            current,
            CalculationSettings {
                date_system: DateSystem::Excel1904,
                mode: CalculationMode::AutomaticExceptTables,
                calc_id: Some(17),
                iterate: true,
                iterate_count: 3,
                iterate_delta: 0.00025,
                full_precision: false,
                ..CalculationSettings::default()
            }
        );
        let manual = CalculationSettings {
            date_system: DateSystem::Excel1900,
            mode: CalculationMode::Manual,
            calc_id: Some(u32::MAX),
            ..current
        };
        write(&mut parts, manual)?;
        let expected = original
            .replace("date1904='true'", "date1904='0'")
            .replace("calcMode='autoNoTable'", "calcMode='manual'")
            .replace("calcId='00017'", "calcId='4294967295'");
        assert_eq!(parts.text(MAIN)?, expected);
        assert_eq!(settings(&parts)?, manual);
        let changed = CalculationSettings {
            calc_id: None,
            calc_on_save: false,
            ..manual
        };
        write(&mut parts, changed)?;
        assert_eq!(
            parts.text(MAIN)?,
            expected
                .replace("calcId='4294967295'", "")
                .replace("<s:calcPr ", r#"<s:calcPr calcOnSave="0" "#)
        );
        assert_eq!(settings(&parts)?, changed);
    }
    Ok(())
}

#[test]
fn invalid_xml_is_rejected_before_any_repair_or_output() -> Result<()> {
    for class in CLASSES {
        for (before, after) in [
            ("<workbookPr/><workbookPr/>", ""),
            ("<workbookPr date1904='2'/>", ""),
            ("", "<calcPr/><calcPr/>"),
            ("", "<calcPr calcMode='automatic'/>"),
            ("", "<calcPr refMode='0'/>"),
            ("", "<calcPr calcOnSave='on'/>"),
            ("", "<calcPr fullCalcOnLoad='2'/>"),
            ("", "<calcPr forceFullCalc='yes'/>"),
            ("", "<calcPr calcId='4294967296'/>"),
            ("", "<calcPr calcId='-1'/>"),
            ("", "<calcPr iterate='False'/>"),
            ("", "<calcPr iterate='true' iterateCount='0'/>"),
            ("", "<calcPr iterateCount='2.5'/>"),
            ("", "<calcPr iterateDelta='-0.1'/>"),
            ("", "<calcPr iterateDelta='NaN'/>"),
            ("", "<calcPr iterateDelta='1E309'/>"),
            ("", "<calcPr fullPrecision=''/>"),
            ("", "<calcPr calcCompleted='x'/>"),
            ("", "<calcPr concurrentCalc='x'/>"),
            ("", "<calcPr concurrentManualCount='-1'/>"),
        ] {
            let mut parts = fixture(class, before, after)?;
            let original = parts.clone();
            assert_eq!(settings(&parts), Err(Error::InvalidXml), "{before}{after}");
            assert_eq!(
                write(&mut parts, CalculationSettings::default()),
                Err(Error::InvalidXml)
            );
            assert!(parts.unchanged(&original, MAIN));
        }
    }
    Ok(())
}

#[test]
fn unsupported_epochs_and_invalid_iteration_settings_are_atomic() -> Result<()> {
    for class in CLASSES {
        let mut parts = fixture(
            class,
            "",
            "<calcPr iterate='1' iterateCount='1' iterateDelta='0'/>",
        )?;
        let original = parts.clone();
        let base = settings(&parts)?;
        assert_eq!(base.iterate_count, 1);
        assert_eq!(base.iterate_delta, 0.);
        for invalid in [
            CalculationSettings {
                date_system: DateSystem::ODF,
                ..base
            },
            CalculationSettings {
                iterate_count: 0,
                ..base
            },
            CalculationSettings {
                iterate_delta: -1.,
                ..base
            },
            CalculationSettings {
                iterate_delta: f64::NAN,
                ..base
            },
            CalculationSettings {
                iterate_delta: f64::INFINITY,
                ..base
            },
        ] {
            assert_eq!(write(&mut parts, invalid), Err(Error::Unrepresentable));
            assert!(parts.unchanged(&original, MAIN));
        }
        let valid = CalculationSettings {
            calc_id: Some(9),
            iterate_delta: 0.125,
            ..base
        };
        write(&mut parts, valid)?;
        assert_eq!(settings(&parts)?, valid);
    }
    Ok(())
}

#[test]
fn selected_alternate_settings_are_read_but_never_overwritten_in_one_branch() -> Result<()> {
    for class in CLASSES {
        let mut parts = fixture(
            class,
            "<workbookPr date1904='false'/>",
            r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:eoc">
            <mc:Choice Requires="x"><calcPr calcMode="autoNoTable"/></mc:Choice>
            <mc:Fallback><calcPr calcMode="manual"/></mc:Fallback></mc:AlternateContent>"#,
        )?;
        let original = parts.clone();
        let active = settings(&parts)?;
        assert_eq!(active.mode, CalculationMode::Manual);
        write(&mut parts, active)?;
        assert!(parts.unchanged(&original, MAIN));
        let changed = CalculationSettings {
            date_system: DateSystem::Excel1904,
            mode: CalculationMode::Automatic,
            ..active
        };
        assert_eq!(write(&mut parts, changed), Err(Error::Unrepresentable));
        assert!(parts.unchanged(&original, MAIN));
        let only_date = CalculationSettings {
            date_system: DateSystem::Excel1904,
            ..active
        };
        write(&mut parts, only_date)?;
        assert_eq!(
            parts.text(MAIN)?,
            original
                .text(MAIN)?
                .replace("date1904='false'", "date1904='1'")
        );
    }
    Ok(())
}

#[test]
fn a_later_calculation_request_only_overrides_the_load_flag() -> Result<()> {
    for class in CLASSES {
        let mut parts = opc::blank(DocumentApp::Table, class)?;
        let expected = CalculationSettings {
            date_system: DateSystem::Excel1904,
            mode: CalculationMode::AutomaticExceptTables,
            calc_id: Some(17),
            calc_on_save: false,
            force_full_calc: true,
            iterate: true,
            ..CalculationSettings::default()
        };
        write(&mut parts, expected)?;
        let (_, doc) = crate::Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let mut ticket = doc.begin_calculation(start.version())?;
        ticket.set_recalculate_on_load(true);
        let requested = doc.publish_calculation(ticket, [])?;
        crate::sheet::cache::write(&mut parts, start.model(), &requested, start.model().order())?;
        assert_eq!(
            settings(&parts)?,
            CalculationSettings {
                full_calc_on_load: true,
                ..expected
            }
        );
    }
    Ok(())
}

#[test]
fn a_package_larger_than_one_tree_keeps_its_settings_writable() -> Result<()> {
    let mut parts = fixture(Conformance::Transitional, "", "")?;
    parts.add_bytes("xl/large.xml", vec![b' '; crate::MAX_EXPANDED_BYTES])?;
    let expected = CalculationSettings {
        full_calc_on_load: true,
        ..CalculationSettings::default()
    };
    write_cache(&mut parts, expected, Some(false))?;
    assert_eq!(settings(&parts)?, expected);
    Ok(())
}
