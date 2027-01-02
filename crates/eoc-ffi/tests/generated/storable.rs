//! No edit may be accepted that the format of the open document cannot store.
use super::*;

const PARAGRAPH: &str = "paragraph";
const UNDERLINES: [&str; 20] = [
    "none",
    "single",
    "double",
    "words",
    "heavy",
    "dotted",
    "dotted_heavy",
    "dash",
    "dash_heavy",
    "dash_long",
    "dash_long_heavy",
    "dot_dash",
    "dot_dash_heavy",
    "dot_dot_dash",
    "dot_dot_dash_heavy",
    "wavy",
    "wavy_heavy",
    "wavy_double",
    "accounting",
    "double_accounting",
];

fn kind(name: &'static str, fields: &[Field]) -> Part {
    Record(with(vec![("kind", Word(name))], fields))
}

/// One step for each property a text can have.
fn formats(target: &'static str) -> Vec<Step> {
    let mut forms: Vec<Vec<Field>> = [
        "bold",
        "italic",
        "hidden",
        "caps",
        "small_caps",
        "rtl",
        "snap_to_grid",
    ]
    .into_iter()
    .flat_map(|name| [vec![(name, Yes(true))], vec![(name, Yes(false))]])
    .collect();
    forms.extend([
        vec![("font", Word("Arial"))],
        vec![("language", Word("de-DE"))],
        vec![("alt_language", Word("zh-CN"))],
        vec![("size_pt", Real(10.5))],
        vec![("size_pt", Real(10.25))],
        vec![("color", Word("1F4E79"))],
        vec![("highlight", Word("FFFF00"))],
        vec![("highlight", Word("1F4E79"))],
        vec![
            ("underline", Word("single")),
            ("underline_color", Word("FF0000")),
        ],
        vec![("spacing", Int(20))],
        vec![("position", Int(6))],
        vec![("kern", Int(20))],
        vec![("width_percent", Int(80))],
        vec![("baseline", Int(30_000))],
    ]);
    for asked in [true, false] {
        let kinds = record(&[
            ("standard", Yes(asked)),
            ("contextual", Yes(asked)),
            ("historical", Yes(false)),
            ("discretional", Yes(false)),
        ]);
        forms.push(vec![("ligatures", kinds)]);
    }
    for (name, values) in [
        ("script", &["baseline", "subscript", "superscript"][..]),
        ("strike", &["none", "single", "double"]),
        ("emphasis", &["none", "dot", "comma", "circle", "under_dot"]),
        ("underline", &UNDERLINES),
    ] {
        forms.extend(values.iter().map(|value| vec![(name, Word(value))]));
    }
    forms
        .into_iter()
        .map(|form| {
            let fields = vec![text_of(Made(target), 0, 2), ("format", Record(form))];
            step("format_text", fields)
        })
        .collect()
}

fn figures(slide: Option<Part>) -> Vec<Step> {
    let crop = record(&[
        ("left", Int(10_000)),
        ("top", Int(0)),
        ("right", Int(0)),
        ("bottom", Int(0)),
    ]);
    let path = |segments: Vec<Part>, even_odd| {
        kind(
            "path",
            &[("even_odd", Yes(even_odd)), ("segments", List(segments))],
        )
    };
    let begin = || record(&[("kind", Word("move")), ("to", point(0, 0))]);
    let line = |x, y| record(&[("kind", Word("line")), ("to", point(x, y))]);
    let curve = record(&[
        ("kind", Word("cubic")),
        ("first", point(1, 0)),
        ("second", point(1, 1)),
        ("to", point(0, 1)),
    ]);
    [
        kind("rectangle", &[]),
        kind("ellipse", &[]),
        kind("text_box", &[("text", Word("words"))]),
        kind("text_box", &[("text", Word(""))]),
        picture(Nothing),
        picture(crop),
        path(vec![begin(), line(1, 1)], false),
        path(vec![begin(), line(1, 0), line(0, 1), Word("close")], false),
        path(vec![begin(), line(1, 0), line(0, 1), Word("close")], true),
        path(vec![begin(), curve], false),
    ]
    .into_iter()
    .map(|figure| {
        let mut fields = vec![frame(8, 8, 8, 8), ("figure", figure)];
        fields.extend(slide.clone().map(|slide| ("slide", slide)));
        step("insert_drawing", fields)
    })
    .collect()
}

fn document_forms() -> (Vec<Step>, Vec<Step>) {
    let setup = vec![
        step("insert_paragraph", vec![("text", Word("words"))])
            .makes(PARAGRAPH, EOC_ITEMS_NEW_OBJECTS),
        step("insert_comment", {
            with(vec![text_of(Made(PARAGRAPH), 0, 2)], &written("note"))
        })
        .makes("comment", EOC_ITEMS_CHANGED_COMMENTS),
        step("insert_table", vec![("rows", Int(3)), ("columns", Int(3))])
            .makes("table", EOC_ITEMS_NEW_OBJECTS),
        step("insert_paragraph", vec![("text", Word("heading"))])
            .makes("heading", EOC_ITEMS_NEW_OBJECTS),
        step("set_paragraph_format", {
            let format = record(&[("heading_level", Int(2))]);
            vec![("object", Made("heading")), ("format", format)]
        }),
        step("insert_paragraph", vec![("text", Word("centered"))])
            .makes("centered", EOC_ITEMS_NEW_OBJECTS),
        step("set_paragraph_format", {
            let format = record(&[("alignment", Word("center"))]);
            vec![("object", Made("centered")), ("format", format)]
        }),
        step("insert_paragraph", vec![("text", Word("look"))]).makes("look", EOC_ITEMS_NEW_OBJECTS),
        step("format_text", {
            let format = record(&[("bold", Yes(true)), ("color", Word("1F4E79"))]);
            vec![text_of(Made("look"), 0, 4), ("format", format)]
        }),
        step("insert_paragraph", vec![("text", Word("font"))]).makes("font", EOC_ITEMS_NEW_OBJECTS),
        step("format_text", {
            let format = record(&[("font", Word("Arial")), ("size_pt", Int(14))]);
            vec![text_of(Made("font"), 0, 4), ("format", format)]
        }),
    ];
    let comment = || ("comment", Made("comment"));
    let object = || ("object", Made(PARAGRAPH));
    let mut forms = formats(PARAGRAPH);
    forms.extend(figures(None));
    for alignment in ["start", "center", "end", "justify", "distribute"] {
        let format = record(&[("alignment", Word(alignment))]);
        forms.push(step(
            "set_paragraph_format",
            vec![object(), ("format", format)],
        ));
    }
    for level in [1, 6, 9, 10] {
        let format = record(&[("heading_level", Int(level))]);
        forms.push(step(
            "set_paragraph_format",
            vec![object(), ("format", format)],
        ));
    }
    forms.extend([
        step("insert_paragraph", vec![("text", Word(""))]),
        step("insert_paragraph", vec![("text", Word("a\tb"))]),
        step("insert_paragraph", vec![("text", Word("a\nb"))]),
        step(
            "replace_text",
            vec![text_of(Made(PARAGRAPH), 1, 3), ("to", Word("文\t"))],
        ),
        step("duplicate", vec![object()]),
        step("remove_object", vec![object()]),
        step("move_object", vec![object(), ("to", Int(0))]),
        step(
            "insert_table",
            vec![
                ("before", Made(PARAGRAPH)),
                ("rows", Int(1)),
                ("columns", Int(1)),
            ],
        ),
        step("insert_table", vec![("rows", Int(4)), ("columns", Int(9))]),
        step(
            "merge_cells",
            vec![("object", Made("table")), ("range", Word("A1:B1"))],
        ),
        step(
            "merge_cells",
            vec![("object", Made("table")), ("range", Word("A1:A2"))],
        ),
        step(
            "merge_cells",
            vec![("object", Made("table")), ("range", Word("A1:B2"))],
        ),
        step("duplicate", vec![("object", Made("table"))]),
        step("remove_object", vec![("object", Made("table"))]),
        step(
            "insert_comment",
            with(vec![text_of(Made(PARAGRAPH), 2, 4)], &written("two")),
        ),
        step(
            "insert_comment",
            with(vec![text_of(Made(PARAGRAPH), 1, 1)], &written("two")),
        ),
        step("reply_to_comment", with(vec![comment()], &written("yes"))),
        step("resolve_comment", vec![comment(), ("resolved", Yes(true))]),
        step("remove_comment", vec![comment()]),
        step(
            "insert_style",
            vec![("format", record(&[("bold", Yes(true))]))],
        ),
    ]);
    // A new table takes over the look of the paragraph behind it.
    for paragraph in ["heading", "centered", "look", "font"] {
        forms.push(step(
            "insert_table",
            vec![
                ("before", Made(paragraph)),
                ("rows", Int(2)),
                ("columns", Int(2)),
            ],
        ));
        forms.push(step(
            "insert_paragraph_after",
            vec![("after", Made(paragraph)), ("text", Word("next"))],
        ));
    }
    (setup, forms)
}

fn table_forms() -> (Vec<Step>, Vec<Step>) {
    let sheet = || ("sheet", Object(0));
    let cell = |name| record(&[("sheet", Object(0)), ("cell", Word(name))]);
    let area = |name| record(&[("sheet", Object(0)), ("range", Word(name))]);
    let set = |name, value| {
        step(
            "set_cell",
            vec![sheet(), ("cell", Word(name)), ("value", value)],
        )
    };
    let setup = vec![
        set("A1", Int(3)),
        set("A2", Int(1)),
        set("B1", Word("text")),
        step("add_sheet", vec![("name", Word("Two"))]),
        step(
            "insert_comment",
            with(vec![("target", cell("A1"))], &written("note")),
        )
        .makes("note", EOC_ITEMS_CHANGED_COMMENTS),
        step(
            "insert_thread",
            with(vec![("target", cell("A2"))], &written("question")),
        )
        .makes("thread", EOC_ITEMS_CHANGED_COMMENTS),
    ];
    let source = |text| ("formula", Word(text));
    let mut forms = vec![
        set("C1", Yes(true)),
        set("C1", Real(1e300)),
        set("C1", Word("")),
        set("C1", Word("a\nb")),
        set("C1", record(&[("error", Word("#N/A"))])),
        set("C1", record(&[source("=SUM(A1:A2)")])),
        set("C1", record(&[source("=Two!A1")])),
        set("C1", record(&[source("=XLOOKUP(1,A1:A2,A1:A2)")])),
        set("XFD1048576", Int(1)),
    ];
    for code in [
        "0.00",
        "yyyy-mm-dd",
        "#,##0 \"x\";[Red]-0",
        "@",
        "General",
        "[h]:mm",
    ] {
        forms.push(step(
            "set_number_format",
            vec![sheet(), ("range", Word("A1:A2")), ("code", Word(code))],
        ));
    }
    for visibility in ["visible", "hidden", "very_hidden"] {
        let fields = vec![("sheet", Object(1)), ("visibility", Word(visibility))];
        forms.push(step("set_sheet_visibility", fields));
    }
    for axis in ["rows", "columns"] {
        for change in ["insert", "delete"] {
            forms.push(step(
                "resize_sheet",
                vec![
                    sheet(),
                    ("axis", Word(axis)),
                    ("at", Int(0)),
                    ("count", Int(1)),
                    ("change", Word(change)),
                ],
            ));
        }
        forms.push(step(
            "insert_cut",
            vec![
                ("source", area("A1:A1")),
                ("before", cell("C3")),
                ("axis", Word(axis)),
            ],
        ));
    }
    forms.extend([
        step("merge_cells", vec![sheet(), ("range", Word("D1:E2"))]),
        step(
            "fill_cells",
            vec![("source", area("A1:A2")), ("destination", area("A1:A9"))],
        ),
        step(
            "copy_range",
            vec![("source", area("A1:B2")), ("to", cell("D4"))],
        ),
        step(
            "move_range",
            vec![("source", area("A1:B2")), ("to", cell("D4"))],
        ),
        step(
            "set_array_formula",
            vec![
                sheet(),
                ("range", Word("D1:D2")),
                ("formula", Word("=A1:A2*2")),
            ],
        ),
        step("copy_sheet", vec![sheet(), ("name", Word("Again"))]),
        step("move_sheet", vec![sheet(), ("to", Int(2))]),
        step("protect_sheet", vec![sheet(), ("protect", Yes(true))]),
        step("protect_structure", vec![("protect", Yes(true))]),
        step("protect_structure", vec![("protect", Yes(false))]),
        step(
            "define_name",
            vec![("name", Word("Total")), ("source", Word("=Two!$A$1"))],
        ),
        step(
            "define_name",
            vec![
                sheet(),
                ("name", Word("Own")),
                ("source", Word("=Two!$A$1")),
            ],
        ),
        step(
            "insert_comment",
            with(vec![("target", cell("C3"))], &written("two")),
        ),
        step(
            "insert_thread",
            with(vec![("target", cell("C4"))], &written("two")),
        ),
        step(
            "edit_note",
            vec![("comment", Made("note")), ("text", Word("other"))],
        ),
        step(
            "show_note",
            vec![("comment", Made("note")), ("visible", Yes(true))],
        ),
        step("remove_comment", vec![("comment", Made("note"))]),
        step(
            "reply_to_comment",
            with(vec![("comment", Made("thread"))], &written("yes")),
        ),
        step(
            "edit_comment",
            vec![("comment", Made("thread")), ("text", Word("other"))],
        ),
        step(
            "resolve_comment",
            vec![("comment", Made("thread")), ("resolved", Yes(true))],
        ),
        step("remove_comment", vec![("comment", Made("thread"))]),
        step(
            "insert_style",
            vec![("format", record(&[("bold", Yes(true))]))],
        ),
    ]);
    (setup, forms)
}

fn transitions() -> Vec<Part> {
    let mut effects: Vec<Part> = [
        "none",
        "fade_smoothly",
        "fade_through_black",
        "cut_through_black",
        "push_left",
        "push_up",
        "cover_left",
        "uncover_left",
        "wipe_right",
        "split_vertical_out",
        "dissolve",
    ]
    .into_iter()
    .map(Word)
    .collect();
    for mode in ["object", "word", "character"] {
        effects.push(kind("morph", &[("mode", Word(mode))]));
    }
    for page in ["push", "cover", "uncover"] {
        for direction in ["right", "down", "up_left"] {
            effects.push(kind(
                "move",
                &[("page", Word(page)), ("direction", Word(direction))],
            ));
        }
    }
    let out = |yes| ("out", Yes(yes));
    let vertical = |yes| ("vertical", Yes(yes));
    for pattern in [
        kind("wipe", &[("edge", Word("left"))]),
        kind("barn", &[vertical(false), out(false)]),
        kind("blinds", &[vertical(true)]),
        kind("box", &[out(true)]),
        kind("checkerboard", &[("down", Yes(true))]),
        kind("circle", &[out(true)]),
        kind("diamond", &[out(true)]),
        Word("dissolve"),
        kind("plus", &[out(true)]),
        kind("random_bars", &[vertical(true)]),
        kind("strips", &[("corner", Word("up_left"))]),
        Word("wedge"),
        kind("wheel", &[("spokes", Int(4))]),
    ] {
        effects.push(kind("reveal", &[("pattern", pattern)]));
    }
    let mut all: Vec<_> = effects
        .into_iter()
        .map(|effect| record(&[("effect", effect)]))
        .collect();
    let fade = |more: Field| record(&[("effect", Word("fade_smoothly")), more]);
    all.extend([
        fade(("duration_ms", Int(1_234))),
        fade(("speed", Word("slow"))),
        fade(("advance_click", Yes(false))),
        fade(("advance_after_ms", Int(5_000))),
    ]);
    all
}

fn slide_forms() -> (Vec<Step>, Vec<Step>) {
    let drawn = |label, place: Field, figure| {
        let fields = vec![("slide", Slide(0)), place, ("figure", figure)];
        step("insert_drawing", fields).makes(label, EOC_ITEMS_NEW_OBJECTS)
    };
    let remark = || {
        record(&[
            ("slide", Slide(0)),
            ("x_emu", Int(INCH)),
            ("y_emu", Int(INCH)),
        ])
    };
    let setup = vec![
        step("insert_slide", vec![("at", Int(1))]),
        step("insert_slide", vec![("at", Int(1))]),
        drawn("a", frame(4, 4, 8, 8), kind("rectangle", &[])),
        drawn("b", frame(16, 6, 6, 6), kind("ellipse", &[])),
        drawn("c", frame(40, 20, 10, 6), kind("rectangle", &[])),
        drawn(
            "t",
            frame(4, 30, 20, 6),
            kind("text_box", &[("text", Word("words"))]),
        ),
        drawn("p", frame(30, 30, 8, 8), picture(Nothing)),
        step(
            "insert_comment",
            with(vec![("target", remark())], &written("note")),
        )
        .makes("remark", EOC_ITEMS_CHANGED_COMMENTS),
    ];
    let on = |labels: &[&'static str], more: &[Field]| {
        let objects = List(labels.iter().map(|label| Made(label)).collect());
        with(vec![("slide", Slide(0)), ("objects", objects)], more)
    };
    let all = ["a", "b", "c"];
    let mut forms = formats("t");
    forms.extend(figures(Some(Slide(0))));
    for transition in transitions() {
        forms.push(step(
            "set_transition",
            vec![("slide", Slide(0)), ("transition", transition.clone())],
        ));
        forms.push(step(
            "set_all_transitions",
            vec![("transition", transition)],
        ));
    }
    for align in ["left", "center", "right", "top", "middle", "bottom"] {
        for to in ["selection", "slide", "first"] {
            let fields = on(&all, &[("align", Word(align)), ("to", Word(to))]);
            forms.push(step("align_objects", fields));
        }
    }
    for axis in ["horizontal", "vertical"] {
        forms.push(step(
            "distribute_objects",
            on(&all, &[("axis", Word(axis))]),
        ));
    }
    for size in ["width", "height", "both"] {
        forms.push(step("match_object_size", on(&all, &[("size", Word(size))])));
    }
    for order in ["back", "backward", "forward", "front"] {
        forms.push(step("order_objects", on(&["b"], &[("order", Word(order))])));
    }
    for label in ["a", "t", "p"] {
        forms.push(step(
            "rotate_objects",
            on(&[label], &[("angle", Int(2_700_000))]),
        ));
        forms.push(step("group_objects", on(&["b", label], &[])));
        forms.push(step("remove_object", vec![("object", Made(label))]));
        forms.push(step("duplicate", vec![("object", Made(label))]));
    }
    forms.push(step(
        "rotate_objects",
        on(
            &all,
            &[("angle", Int(5_400_000)), ("center_emu", point(2, 2))],
        ),
    ));
    for action in [
        Nothing,
        Word("next"),
        Word("previous"),
        Word("first"),
        Word("last"),
        Word("last_viewed"),
        Word("end"),
    ] {
        forms.push(step(
            "set_show_action",
            vec![("object", Made("a")), ("action", action)],
        ));
    }
    for show in [
        Word("presenter"),
        kind("window", &[("scrollbar", Yes(true))]),
        kind("kiosk", &[("restart_ms", Int(60_000))]),
    ] {
        for pages in [
            Word("all"),
            kind("range", &[("first", Int(1)), ("last", Int(2))]),
            kind("range", &[("first", Int(2))]),
        ] {
            forms.push(step(
                "set_show_setup",
                vec![
                    ("kind", show.clone()),
                    ("pages", pages),
                    ("repeat", Yes(true)),
                    ("pause_ms", Int(1_000)),
                    ("timings", Yes(false)),
                    ("animations", Yes(false)),
                    ("narration", Yes(false)),
                ],
            ));
        }
    }
    let crop = record(&[
        ("left", Int(20_000)),
        ("top", Int(0)),
        ("right", Int(0)),
        ("bottom", Int(0)),
    ]);
    let section = record(&[("name", Word("Start")), ("first", Slide(0))]);
    let show = record(&[("name", Word("Short")), ("slides", List(vec![Slide(0)]))]);
    forms.extend([
        step("move_objects", on(&all, &[("by_emu", point(1, 0))])),
        step("crop_objects", on(&["p"], &[("crop", crop)])),
        step(
            "connect_objects",
            vec![("start", Made("a")), ("end", Made("b"))],
        ),
        step(
            "connect_objects",
            vec![("start", Made("t")), ("end", Made("p"))],
        ),
        step(
            "set_slide_link",
            vec![("object", Made("a")), ("slide", Slide(1))],
        ),
        step(
            "set_slide_link",
            vec![("object", Made("t")), ("slide", Slide(1))],
        ),
        step(
            "hide_slide",
            vec![("slide", Slide(0)), ("hidden", Yes(true))],
        ),
        step(
            "set_notes",
            vec![("slide", Slide(0)), ("text", Word("say\nit"))],
        ),
        step("duplicate_slide", vec![("slide", Slide(0))]),
        step("move_slide", vec![("slide", Slide(0)), ("to", Int(2))]),
        step("remove_slide", vec![("slide", Slide(0))]),
        step(
            "insert_comment",
            with(vec![("target", remark())], &written("two")),
        ),
        step(
            "edit_comment",
            vec![("comment", Made("remark")), ("text", Word("other"))],
        ),
        step(
            "reply_to_comment",
            with(vec![("comment", Made("remark"))], &written("yes")),
        ),
        step(
            "resolve_comment",
            vec![("comment", Made("remark")), ("resolved", Yes(true))],
        ),
        step("remove_comment", vec![("comment", Made("remark"))]),
        step("set_sections", vec![("sections", List(vec![section]))]),
        step("set_custom_shows", vec![("shows", List(vec![show]))]),
        step("set_slide_setup", vec![("first_number", Int(3))]),
        step(
            "set_slide_setup",
            vec![("first_number", Int(1)), size("notes_size", 7, 10)],
        ),
        step("set_slide_size", vec![size("size", 12, 7)]),
        step(
            "resize_slides",
            vec![size("size", 12, 7), ("how", Word("fit"))],
        ),
        step(
            "resize_slides",
            vec![size("size", 12, 7), ("how", Word("fill"))],
        ),
        step(
            "insert_style",
            vec![("format", record(&[("bold", Yes(true))]))],
        ),
    ]);
    (setup, forms)
}

#[test]
fn what_an_edit_accepts_can_be_stored() {
    let host = Host::new();
    let folder = scratch("storable");
    let mut lost = Vec::new();
    for (app, number, (setup, forms)) in [
        (DocumentApp::Doc, EOC_APP_DOC, document_forms()),
        (DocumentApp::Table, EOC_APP_TABLE, table_forms()),
        (DocumentApp::Show, EOC_APP_SHOW, slide_forms()),
    ] {
        let desk = Desk::new(&host, &folder.join(format!("kept-{number}")), number);
        let formats = [
            app.ooxml(Transitional),
            app.odf(V1_4),
            app.odf(V1_2),
            app.odf(V1_3),
            app.odf(V1_4Extended),
        ];
        for (format, new) in formats.into_iter().flat_map(|f| [(f, false), (f, true)]) {
            // A document that was never stored follows the format it was made for.
            let mut pair = if new {
                Pair::created(&host, &desk, format)
            } else {
                Pair::new(&host, &desk, &empty(format))
            };
            for step in &setup {
                if let Ok(None) = pair.attempt(step) {
                    lost.push(format!("{format:?} setup {step:?}"));
                    pair.undo();
                    pair.look();
                }
            }
            let [clean, _] = pair.stored();
            let (mut stored, mut refused) = (0, 0);
            for step in &forms {
                match pair.attempt(step) {
                    Ok(Some(file)) => {
                        stored += 1;
                        if Ok(&file) == clean.as_ref() {
                            eprintln!("unchanged {format:?} {} {:?}", step.name, step.fields);
                            continue;
                        }
                    }
                    Ok(None) => lost.push(format!("{format:?} {} {:?}", step.name, step.fields)),
                    Err((key, _)) => {
                        refused += 1;
                        eprintln!("refused {format:?} {} {key} {:?}", step.name, step.fields);
                        continue;
                    }
                }
                pair.undo();
                pair.look();
                if pair.stored()[0] != clean {
                    lost.push(format!(
                        "{format:?} undo of {} {:?}",
                        step.name, step.fields
                    ));
                }
            }
            eprintln!("storable {format:?} new {new}: stored {stored} refused {refused}");
            lost.append(&mut pair.problems);
            must(eoc_worker_discard_document(desk.0, pair.document));
        }
    }
    assert!(lost.is_empty(), "{} lost\n{}", lost.len(), lost.join("\n"));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

/// ODF has one answer to a click for the whole presentation.
#[test]
fn slides_of_an_open_document_presentation_go_on_in_one_way() {
    let host = Host::new();
    let folder = scratch("clicks");
    let desk = Desk::new(&host, &folder.join("kept"), EOC_APP_SHOW);
    let mut pair = Pair::new(&host, &desk, &empty(FileFormat::Odp(V1_4)));
    let waits = |slide: Option<usize>, click| {
        let transition = record(&[("effect", Word("none")), ("advance_click", Yes(click))]);
        match slide {
            Some(slide) => step(
                "set_transition",
                vec![("slide", Slide(slide)), ("transition", transition)],
            ),
            None => step("set_all_transitions", vec![("transition", transition)]),
        }
    };
    let slide = || step("insert_slide", vec![("at", Int(1))]);
    for step in [slide(), slide(), waits(None, false)] {
        assert!(matches!(pair.attempt(&step), Ok(Some(_))), "{step:?}");
    }
    let refused = pair.apply(&[waits(Some(0), true)]).unwrap_err().0;
    assert_eq!(refused, "model.format_loss.advance_click");
    pair.look();
    // Together the slides change their rule, and a new one follows it.
    let all: Vec<_> = (0..pair.here.slides.len())
        .map(|slide| waits(Some(slide), true))
        .collect();
    assert_eq!(pair.apply(&all), Ok(()));
    pair.look();
    assert!(matches!(pair.attempt(&slide()), Ok(Some(_))));
    assert!(pair.problems.is_empty(), "{:?}", pair.problems);
    must(eoc_worker_discard_document(desk.0, pair.document));
    drop(pair);
    drop(desk);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}
