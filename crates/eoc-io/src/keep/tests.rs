use super::*;

fn json(data: &str) -> Vec<u8> {
    [MARKER, data.as_bytes()].concat()
}

fn slides(records: &str) -> Vec<u8> {
    json(&format!(r#"{{"version":1,"slides":[{records}]}}"#))
}

#[test]
fn foreign_bytes_and_damaged_markers_are_distinct() -> Result<()> {
    for bytes in [
        b"".as_slice(),
        b"\xff\x00",
        b"elyshow\n",
        b"1ElyShow\n",
        b"Ely",
    ] {
        assert!(decode(bytes, 0)?.is_empty());
    }
    for bytes in [
        b"ElyShow".as_slice(),
        b"ElyShow\r\n{}",
        b"ElyShow {}",
        b"ElyShow\n",
        b"ElyShow\n\xff",
    ] {
        assert_eq!(decode(bytes, 0), Err(Error::InvalidShowComment));
    }
    assert!(decode(&slides(""), 0)?.is_empty());
    Ok(())
}

#[test]
fn missing_and_null_legacy_fields_have_the_same_defaults() -> Result<()> {
    let expected = SlideSettings {
        score: Some(Scoreboard {
            path: None,
            name: "初版往返校验文本".into(),
            sheet: "Sheet1".into(),
        }),
        timer: Some(Countdown {
            id: 1,
            seconds: 90,
            spot: TimerSpot::Top,
            at: None,
            ahead: false,
            ending: TimerEnding::None,
            sound: TimerSound::None,
        }),
    };
    for record in [
        r#"{"slide":0,"score":{"name":"初版往返校验文本","sheet":"Sheet1"},
            "timer":{"id":1,"seconds":90,"spot":"top"}}"#,
        r#"{"slide":0,"score":{"name":"初版往返校验文本","sheet":"Sheet1","path":null},
            "timer":{"id":1,"seconds":90,"spot":"top","at":null,"ahead":null,
            "ending":null,"sound":null}}"#,
    ] {
        assert_eq!(decode(&slides(record), 1)?[&0], expected);
    }
    Ok(())
}

#[test]
fn all_timer_names_and_coordinates_round_trip_by_target_index() -> Result<()> {
    let source = slides(
        r#"{"slide":0,"timer":{"id":1,"seconds":1,"spot":"top","ending":"none","sound":"none"}},
           {"slide":1,"timer":{"id":2,"seconds":2,"spot":"center","ending":"flash","sound":"bell"}},
           {"slide":2,"timer":{"id":3,"seconds":3,"spot":"bottom","ending":"confetti","sound":"alarm"}},
           {"slide":3,"score":{"path":"../1.xlsx","name":"修订后往返校验文本","sheet":"Sheet1"},
            "timer":{"id":4,"seconds":86400,"spot":"corner","at":[0,1],"ahead":true,
                     "ending":"balloons","sound":"fanfare"}}"#,
    );
    let records = decode(&source, 4)?;
    let mut model = Model::default();
    model.begin_slide()?;
    assert!(encode(&model)?.is_empty());
    for (index, (spot, ending, sound)) in [
        (TimerSpot::Top, TimerEnding::None, TimerSound::None),
        (TimerSpot::Center, TimerEnding::Flash, TimerSound::Bell),
        (TimerSpot::Bottom, TimerEnding::Confetti, TimerSound::Alarm),
        (
            TimerSpot::Corner,
            TimerEnding::Balloons,
            TimerSound::Fanfare,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let settings = &records[&index];
        let timer = settings.timer.unwrap();
        assert_eq!(
            (timer.spot, timer.ending, timer.sound),
            (spot, ending, sound)
        );
        let id = model.begin_slide()?;
        model.set_slide_settings(id, settings.clone())?;
    }
    let last = &records[&3];
    assert_eq!(last.timer.unwrap().at, Some([0.0, 1.0]));
    assert!(last.timer.unwrap().ahead);
    assert_eq!(
        last.score.as_ref().unwrap().path.as_deref(),
        Some("../1.xlsx")
    );
    let id = model.slides()[4];
    model.move_slide(id, 0)?;
    let encoded = encode(&model)?;
    let written = decode(&encoded, 5)?;
    assert_eq!(written.len(), 4);
    assert_eq!(&written[&0], last);
    assert!(!written.contains_key(&1));
    for index in 0..3 {
        assert_eq!(written[&(index + 2)], records[&index]);
    }
    let json: serde_json::Value = serde_json::from_slice(&encoded[MARKER.len()..]).unwrap();
    assert_eq!(json["slides"][0]["slide"], 0);
    assert_eq!(json["slides"][1]["slide"], 2);
    assert_eq!(json["slides"][0]["timer"]["spot"], "corner");
    assert_eq!(json["slides"][0]["timer"]["ending"], "balloons");
    assert_eq!(json["slides"][0]["timer"]["sound"], "fanfare");
    Ok(())
}

#[test]
fn reject_duplicate_or_out_of_deck_indices_and_duplicate_clocks() {
    for record in [
        r#"{"slide":0},{"slide":0,"timer":null}"#,
        r#"{"slide":2}"#,
        r#"{"slide":18446744073709551615}"#,
    ] {
        assert_eq!(decode(&slides(record), 2), Err(Error::InvalidSlideIndex));
    }
    let records = slides(
        r#"{"slide":0,"timer":{"id":1,"seconds":1,"spot":"top"}},
           {"slide":1,"timer":{"id":1,"seconds":2,"spot":"center"}}"#,
    );
    assert_eq!(decode(&records, 2), Err(Error::InvalidShowComment));
}

#[test]
fn reject_duplicate_fields_unrecognized_data_and_positional_arrays() {
    for data in [
        r#"{"version":1,"slides":[],"version":1}"#,
        r#"{"version":1,"slides":[],"x":1}"#,
        r#"{"version":2,"slides":[]}"#,
        r#"{"version":1}"#,
        r#"{"version":1,"slides":[]}0"#,
        r#"[1,[]]"#,
    ] {
        assert_eq!(decode(&json(data), 1), Err(Error::InvalidShowComment));
    }
    for record in [
        r#"[null,0,null]"#,
        r#"{"slide":0,"score":["1",null,"2"]}"#,
        r#"{"slide":0,"timer":[null,null,null,1,1,null,"top"]}"#,
        r#"{"slide":0,"slide":0}"#,
        r#"{"slide":0,"timer":null,"timer":null}"#,
        r#"{"slide":0,"score":{"path":null,"path":"1","name":"1","sheet":"2"}}"#,
        r#"{"slide":0,"score":{"name":"1","sheet":"2","x":0}}"#,
        r#"{"slide":0,"timer":{"id":1,"id":2,"seconds":1,"spot":"top"}}"#,
        r#"{"slide":0,"x":1}"#,
        r#"{"slide":0,"score":{"name":"1"}}"#,
        r#"{"slide":0,"score":{"name":"1","sheet":"2","path":0}}"#,
        r#"{"slide":0,"timer":{"id":1,"seconds":2}}"#,
    ] {
        assert_eq!(decode(&slides(record), 1), Err(Error::InvalidShowComment));
    }
}

#[test]
fn clock_ids_and_durations_stay_within_timer_bounds() {
    for (id, seconds) in [(0, 1), (u64::MAX, 1), (1, 0), (1, 86_401)] {
        let record =
            format!(r#"{{"slide":0,"timer":{{"id":{id},"seconds":{seconds},"spot":"top"}}}}"#);
        assert_eq!(decode(&slides(&record), 1), Err(Error::InvalidShowComment));
    }
}

#[test]
fn reject_invalid_timer_fields_without_rounding_out_of_range_coordinates() {
    for fields in [
        r#""spot":"x""#,
        r#""spot":"top","ending":"x""#,
        r#""spot":"top","sound":"x""#,
        r#""spot":"top","ahead":1"#,
        r#""spot":"top","at":[0]"#,
        r#""spot":"top","at":[0,1,0]"#,
        r#""spot":"top","at":[0,1.00000001]"#,
        r#""spot":"top","at":[-0.1,0]"#,
        r#""spot":"top","x":1"#,
    ] {
        let record = format!(r#"{{"slide":0,"timer":{{"id":1,"seconds":2,{fields}}}}}"#);
        assert_eq!(decode(&slides(&record), 1), Err(Error::InvalidShowComment));
    }
}

#[test]
fn zip_limit_counts_marker_escaped_json_and_multibyte_values() -> Result<()> {
    let mut model = Model::default();
    let id = model.begin_slide()?;
    let settings = |size| SlideSettings {
        score: Some(Scoreboard {
            path: None,
            name: format!("初版往返校验文本\n{}", "1".repeat(size)),
            sheet: "Sheet1".into(),
        }),
        timer: None,
    };
    model.set_slide_settings(id, settings(0))?;
    let padding = LIMIT - encode(&model)?.len();
    model.set_slide_settings(id, settings(padding))?;
    let mut max = encode(&model)?;
    assert_eq!(max.len(), LIMIT);
    assert_eq!(decode(&max, 1)?[&0], settings(padding));
    max.push(b' ');
    assert_eq!(decode(&max, 1), Err(Error::ShowCommentLimit));
    model.set_slide_settings(id, settings(padding + 1))?;
    assert_eq!(encode(&model), Err(Error::ShowCommentLimit));
    model.set_slide_settings(id, SlideSettings::default())?;
    assert!(encode(&model)?.is_empty());
    Ok(())
}
