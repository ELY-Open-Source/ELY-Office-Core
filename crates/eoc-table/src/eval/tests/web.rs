use super::*;

/// As many elements as asked for, with a few different texts.
fn list(count: usize) -> String {
    let items: String = (0..count).map(|i| format!("<s>{}</s>", i % 3)).collect();
    format!("<t>{items}</t>")
}

#[test]
fn a_path_may_compare_all_items_but_its_work_has_a_limit() {
    let (mut model, at) = book();
    put(&mut model, at.table, [(0, 0, CellValue::Text(list(1_500)))]);
    let distinct = run(&model, at, r#"=FILTERXML(A1,"//s[not(preceding::s=.)]")"#);
    assert_eq!(
        distinct.unwrap().values,
        [Number(0.0), Number(1.0), Number(2.0)]
    );
    assert_eq!(
        run(&model, at, r#"=FILTERXML(A1,"//s[//s[//s[.=9]]]")"#),
        Err(EvalError::Limit)
    );
}

#[test]
fn documents_that_name_other_files_or_entities_are_refused() {
    let (model, at) = book();
    for document in [
        r#"<!DOCTYPE a SYSTEM ""file:///none.dtd""><a>1</a>"#,
        r#"<!DOCTYPE a [<!ENTITY b ""2"">]><a>&b;</a>"#,
        "<a>&b;</a>",
    ] {
        assert_eq!(
            run(&model, at, &format!("=FILTERXML(\"{document}\",\"//a\")"))
                .unwrap()
                .values,
            [Error("#VALUE!".into())],
            "{document}"
        );
    }
}

#[test]
fn deep_documents_and_paths_do_not_exhaust_the_stack_of_a_worker() {
    let run_all = || {
        let (model, at) = book();
        for (source, expected) in [
            (
                r#"=FILTERXML(REPT("<a>",256)&"1"&REPT("</a>",256),"//a[not(a)]")"#,
                Number(1.0),
            ),
            (
                r#"=FILTERXML(REPT("<a>",5000)&"1"&REPT("</a>",5000),"//a")"#,
                Error("#VALUE!".into()),
            ),
            (
                r#"=FILTERXML("<a>1</a>","//a"&REPT("[//a",70)&REPT("]",70))"#,
                Number(1.0),
            ),
            (
                r#"=FILTERXML("<a>1</a>","//a["&REPT("(",500)&"1"&REPT(")",500)&"]")"#,
                Error("#VALUE!".into()),
            ),
        ] {
            assert_eq!(
                run(&model, at, source).unwrap().values,
                [expected],
                "{source}"
            );
        }
    };
    let worker = std::thread::Builder::new().stack_size(1 << 20);
    worker.spawn(run_all).unwrap().join().unwrap();
}
