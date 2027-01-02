//! Proves that eoc.h, the C compiler and the Rust definitions describe the same interface.
mod common;

use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs;
use std::mem::{align_of, offset_of, size_of};

use common::{Language, Link, builds, compile, exports, output, scratch};
use regex::Regex;

const HEADER: &str = include_str!("../include/eoc.h");
const TYPES: &str = include_str!("../src/abi.rs");
const SOURCES: [&str; 18] = [
    include_str!("../src/lib.rs"),
    include_str!("../src/buffer.rs"),
    include_str!("../src/document.rs"),
    include_str!("../src/engine.rs"),
    include_str!("../src/find.rs"),
    include_str!("../src/input.rs"),
    include_str!("../src/operation.rs"),
    include_str!("../src/quota.rs"),
    include_str!("../src/snapshot.rs"),
    include_str!("../src/task.rs"),
    include_str!("../src/view.rs"),
    include_str!("../src/worker.rs"),
    include_str!("../src/worker/background.rs"),
    include_str!("../src/worker/clip.rs"),
    include_str!("../src/worker/content.rs"),
    include_str!("../src/worker/input.rs"),
    include_str!("../src/worker/operation.rs"),
    include_str!("../src/worker/view.rs"),
];

macro_rules! layouts {
    ($($name:ident { $($field:ident),* $(,)? })*) => {{
        let mut lines = BTreeSet::new();
        $(
            lines.insert(format!(
                "{} {} {}",
                stringify!($name), size_of::<eoc_ffi::$name>(), align_of::<eoc_ffi::$name>()
            ));
            // The pattern names every field, so a missing one does not compile.
            #[allow(dead_code)]
            fn $name(value: eoc_ffi::$name) {
                let eoc_ffi::$name { $($field: _),* } = value;
            }
            $(lines.insert(format!(
                "{}.{} {} {}",
                stringify!($name),
                stringify!($field),
                offset_of!(eoc_ffi::$name, $field),
                field_size(|value: &eoc_ffi::$name| &raw const value.$field)
            ));)*
        )*
        lines
    }};
}

fn field_size<T, F>(_: impl Fn(&T) -> *const F) -> usize {
    size_of::<F>()
}

fn rust_layout() -> BTreeSet<String> {
    layouts! {
        eoc_bytes { data, length }
        eoc_text { data, length }
        eoc_revision { revision, calculation, external }
        eoc_target { object, row, column, kind, reserved }
        eoc_rect { x, y, width, height }
        eoc_version_info { size, version, abi_major, abi_minor, product, features }
        eoc_error {
            size, version, status, commit, retryable, edit_index, object, row, column, key_length,
            reserved, key, expected, actual,
        }
        eoc_engine_options {
            size, version, task_threads, max_pending_tasks, max_input_bytes, max_tile_bytes,
        }
        eoc_engine_info {
            size, version, task_threads, max_pending_tasks, max_input_bytes, backend, closing,
            documents, subscriptions, max_tile_bytes, pending_tasks, failed_callbacks,
        }
        eoc_event {
            size, version, kind, status, sequence, engine, subject, document, previous, current,
            phase, commit, read_bytes, written_bytes, elapsed_ns,
        }
        eoc_subscription_options { size, version, events, reserved, callback, release, context }
        eoc_probe_info {
            size, version, app, input, format, variant, read_only, extension_conflict,
        }
        eoc_open_options {
            size, version, source, reserved, data, length, credential, credential_length, file,
        }
        eoc_document_info {
            size, version, app, input, format, variant, read_only, modified, can_undo, can_redo,
            saved_revision, revision,
        }
        eoc_edit {
            size, version, kind, value_kind, target, start, end, text, text_length, number,
        }
        eoc_field { name, name_length, kind, reserved, integer, number, data, length }
        eoc_operation { size, version, name, name_length, fields, count }
        eoc_snapshot_info { size, version, revision, object_count }
        eoc_object_info { size, version, object, kind, reserved, rows, columns }
        eoc_cell_result { size, version, state, value_kind, number, text }
        eoc_recalculate_options {
            size, version, expected, now, seed, cell_limit, command, parallelism,
        }
        eoc_task_info {
            size, version, kind, state, status, result, waited_ns, running_ns, phase, checkpoints,
            read_bytes, written_bytes, revision, failed_cells, replaced,
        }
        eoc_selection { size, version, target, anchor, focus }
        eoc_viewport {
            size, version, width, height, zoom, system_scale, scroll_x, scroll_y, frozen_x,
            frozen_y, angle, right_to_left,
        }
        eoc_draw {
            size, version, kind, angle, object, rgba, page_index, role, role_index, left, top,
            right, bottom,
        }
        eoc_hit { size, version, object, kind, role, role_index, reserved }
        eoc_tile { size, version, area, stride, generation, pixel_format, premultiplied }
        eoc_worker_options { size, version, program, program_length, directory, directory_length, app, reserved }
        eoc_worker_info { size, version, process_id, running }
        eoc_worker_state { size, version, document, revision, object_count }
        eoc_worker_file_options { size, version, path, path_length, credential, credential_length }
        eoc_worker_document_info {
            size, version, document, revision, saved_revision, object_count, app, input, format, variant,
            modified, read_only, can_undo, can_redo, has_file, recovered, unsettled, reserved,
        }
        eoc_worker_lost { size, version, branch, document, path, status, reserved }
        eoc_worker_hit { size, version, target, offset, kind, reserved }
        eoc_worker_mark { size, version, target, corners, kind, reserved }
        eoc_view_info {
            size, version, revision, targets, ranges, composition, focused, can_go_back,
        }
        eoc_find_options {
            size, version, expected, pattern, replacement, flags, scope, target, start, end,
        }
        eoc_worker_clip { size, version, clip, pictures, left_out, lost_changes, confidential }
        eoc_clip_part { size, version, data, start, end, left_out }
        eoc_clip_source {
            size, version, format, year, data, length, start, end, locale, locale_length,
        }
        eoc_worker_pasted {
            size, version, revision, left_out, changed_rules, lost_changes, reserved,
        }
        eoc_quotas {
            size, version, memory, document_memory, task_memory, temporary_disk, high, low,
            reserved_memory, retained_scratch, reclaim_ms, recovery_ms,
        }
        eoc_engine_usage {
            size, version, memory, peak_memory, temporary_disk, running_tasks, queued_tasks,
            pressure, reserved,
        }
        eoc_task_usage { size, version, held_bytes, peak_bytes, cancel_requested, reserved }
    }
}

fn pattern(source: &str) -> Regex {
    Regex::new(source).unwrap()
}

fn uncommented(header: &str) -> String {
    pattern(r"(?s)/\*.*?\*/")
        .replace_all(header, "")
        .into_owned()
}

/// Every struct with its fields as `name: type`, in order, with types spelled as in Rust.
fn c_structs(header: &str) -> Vec<(String, Vec<String>)> {
    let field = pattern(r"^(const )?(\w+) (\*?)(\w+)(?:\[(\d+)\])?$");
    pattern(r"(?s)typedef struct (\w+) \{(.*?)\} (\w+);")
        .captures_iter(header)
        .map(|found| {
            assert_eq!(found[1], found[3]);
            let fields = found[2]
                .split(';')
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(|text| {
                    let part = field.captures(text).unwrap_or_else(|| panic!("{text}"));
                    let mut kind = rust_type(&part[2]);
                    if !part[3].is_empty() {
                        let access = if part.get(1).is_some() {
                            "const"
                        } else {
                            "mut"
                        };
                        kind = format!("*{access} {kind}");
                    }
                    if kind.ends_with("_fn") {
                        kind = format!("Option<{kind}>");
                    }
                    if let Some(length) = part.get(5) {
                        kind = format!("[{kind}; {}]", length.as_str());
                    }
                    format!("{}: {kind}", &part[4])
                })
                .collect();
            (found[1].to_owned(), fields)
        })
        .collect()
}

fn rust_type(name: &str) -> String {
    match name {
        "uint8_t" => "u8",
        "uint32_t" => "u32",
        "int32_t" => "i32",
        "uint64_t" => "u64",
        "int64_t" => "i64",
        "double" => "f64",
        "char" => "c_char",
        "void" => "c_void",
        other => other,
    }
    .to_owned()
}

/// Every function as `name(type, type) -> type`.
fn c_functions(header: &str) -> BTreeSet<String> {
    let parameter = pattern(r"^(const )?(\w+) (\*?)(\w+)$");
    pattern(r"EOC_API (\w+) EOC_CALL (\w+)\(([^)]*)\);")
        .captures_iter(header)
        .map(|found| {
            let parameters: Vec<_> = found[3]
                .split(',')
                .map(str::trim)
                .filter(|&text| text != "void")
                .map(|text| {
                    let part = parameter.captures(text).unwrap_or_else(|| panic!("{text}"));
                    let kind = rust_type(&part[2]);
                    match (&part[3], part.get(1)) {
                        ("", _) => kind,
                        (_, Some(_)) => format!("*const {kind}"),
                        (_, None) => format!("*mut {kind}"),
                    }
                })
                .collect();
            format!(
                "{}({}) -> {}",
                &found[2],
                parameters.join(", "),
                rust_type(&found[1])
            )
        })
        .collect()
}

fn rust_functions() -> BTreeSet<String> {
    let function = pattern(
        r#"#\[unsafe\(no_mangle\)\]\s*pub (?:unsafe )?extern "C" fn (\w+)\(([^)]*)\) -> (\w+)"#,
    );
    let mut found = BTreeSet::new();
    let mut attributes = 0;
    for source in SOURCES {
        attributes += source.matches("no_mangle").count();
        for part in function.captures_iter(source) {
            let parameters: Vec<_> = part[2]
                .split(',')
                .filter_map(|text| text.split_once(':'))
                .map(|(_, kind)| kind.trim())
                .collect();
            found.insert(format!(
                "{}({}) -> {}",
                &part[1],
                parameters.join(", "),
                &part[3]
            ));
        }
    }
    assert_eq!(attributes, found.len());
    found
}

fn names(functions: &BTreeSet<String>) -> BTreeSet<String> {
    functions
        .iter()
        .map(|text| text.split('(').next().unwrap().to_owned())
        .collect()
}

#[test]
fn offsets_sizes_and_constants_agree_between_c_and_rust() {
    let header = uncommented(HEADER);
    let structs = c_structs(&header);
    let constants: Vec<_> =
        pattern(r"(?m)^\s*#define (EOC_\w+) 0x\w+u$|^#define (EOC_\w+) \d+u$|\b(EOC_\w+) = \d+")
            .captures_iter(&header)
            .map(|found| {
                found
                    .iter()
                    .skip(1)
                    .flatten()
                    .next()
                    .unwrap()
                    .as_str()
                    .to_owned()
            })
            .collect();
    assert!(structs.len() > 25 && constants.len() > 100);

    let mut program = String::from("#include <stddef.h>\n#include <stdio.h>\n#include \"eoc.h\"\n");
    program.push_str("#define SIZE(t) printf(\"%s %zu %zu\\n\", #t, sizeof(t), _Alignof(t))\n");
    program.push_str("#define FIELD(t, f) printf(\"%s.%s %zu %zu\\n\", #t, #f, offsetof(t, f), sizeof(((t *)0)->f))\n");
    program.push_str(
        "#define VALUE(n) printf(\"%s=%lld\\n\", #n, (long long)(n))\nint main(void) {\n",
    );
    for (name, fields) in &structs {
        writeln!(program, "SIZE({name});").unwrap();
        for field in fields {
            let field = field.split(':').next().unwrap();
            writeln!(program, "FIELD({name}, {field});").unwrap();
        }
    }
    for name in &constants {
        writeln!(program, "VALUE({name});").unwrap();
    }
    program.push_str("return 0;\n}\n");
    let folder = scratch("layout");
    let source = folder.join("layout.c");
    fs::write(&source, program).unwrap();
    let client = compile(&folder, &source, "include", Language::C, Link::None);
    let printed = output(&client, &[]);
    fs::remove_dir_all(folder).unwrap();
    let (values, layout): (BTreeSet<_>, BTreeSet<_>) = printed
        .lines()
        .map(str::to_owned)
        .partition(|line| line.contains('='));
    assert_eq!(layout, rust_layout());

    let types: BTreeSet<_> = pattern(r"pub const (EOC_\w+): \w+ = ([\w:]+);")
        .captures_iter(TYPES)
        .map(|found| {
            let text = found[2].replace('_', "");
            let value = match text.strip_prefix("0x") {
                _ if &found[2] == "u32::MAX" => u32::MAX,
                Some(digits) => u32::from_str_radix(digits, 16).unwrap(),
                None => text.parse().unwrap(),
            };
            format!("{}={value}", &found[1])
        })
        .collect();
    assert_eq!(values, types);
    assert_eq!(values.len(), constants.len());
}

#[test]
fn field_types_and_signatures_agree_between_the_header_and_rust() {
    let header = uncommented(HEADER);
    let rust: Vec<_> =
        pattern(r"(?s)#\[repr\(C\)\]\s*#\[derive\(Clone, Copy\)\]\s*pub struct (\w+) \{(.*?)\n\}")
            .captures_iter(TYPES)
            .map(|found| {
                let fields = found[2]
                    .lines()
                    .filter_map(|line| line.trim().strip_prefix("pub "))
                    .map(|line| line.trim_end_matches(',').to_owned())
                    .collect::<Vec<_>>();
                (found[1].to_owned(), fields)
            })
            .collect();
    assert_eq!(c_structs(&header), rust);
    assert_eq!(rust.len(), TYPES.matches("pub struct").count());

    let functions = c_functions(&header);
    assert_eq!(
        functions.len(),
        header.matches("EOC_API ").count() - header.matches("#define EOC_API ").count()
    );
    assert_eq!(functions, rust_functions());
    let handle = pattern(r"typedef eoc_handle (\w+);");
    for found in handle.captures_iter(&header) {
        assert!(TYPES.contains(&format!("pub type {} = eoc_handle;", &found[1])));
    }
}

#[test]
fn every_function_states_its_contract() {
    for (index, _) in HEADER
        .match_indices("EOC_API eoc_")
        .chain(HEADER.match_indices("EOC_API uint32_t "))
    {
        assert!(
            HEADER[..index].ends_with("*/\n"),
            "{}",
            &HEADER[index..index + 60]
        );
    }
}

#[test]
fn both_libraries_export_exactly_the_functions_of_the_header() {
    let expected = names(&c_functions(&uncommented(HEADER)));
    let builds = builds();
    assert_eq!(exports(&builds.dynamic_library, false), expected);
    let archived: BTreeSet<_> = exports(&builds.static_library, true)
        .into_iter()
        .filter(|name| name.starts_with("eoc_"))
        .collect();
    assert_eq!(archived, expected);
}

/// Every constant with its value, as `EOC_NAME value`.
fn c_constants(header: &str) -> BTreeSet<String> {
    pattern(r"(?m)#define (EOC_\w+) (\w+)$|\b(EOC_\w+) = (\d+)")
        .captures_iter(header)
        .map(|found| {
            let part = |index| found.get(index).map(|text| text.as_str());
            let (name, value) = (part(1).or(part(3)), part(2).or(part(4)));
            format!("{} {}", name.unwrap(), value.unwrap())
        })
        .collect()
}

#[test]
fn the_older_interface_is_a_prefix_of_the_current_one() {
    let old = uncommented(include_str!("c/v1_0/eoc.h"));
    let new = uncommented(HEADER);
    let (constants, kept) = (c_constants(&new), c_constants(&old));
    assert!(kept.len() > 100);
    let changed: Vec<_> = kept.difference(&constants).collect();
    assert_eq!(changed, ["EOC_ABI_VERSION 0x00010000u"]);
    let callback = pattern(r"typedef \w+\(EOC_CALL \*\w+\)\([^)]*\) EOC_NOEXCEPT;");
    let callbacks = |header| {
        let found: BTreeSet<_> = callback.find_iter(header).map(|m| m.as_str()).collect();
        found
    };
    assert_eq!(callbacks(&old).len(), 2);
    assert!(callbacks(&old).is_subset(&callbacks(&new)));
    let current = c_structs(&new);
    for (name, fields) in c_structs(&old) {
        let (_, newer) = current.iter().find(|(found, _)| *found == name).unwrap();
        assert!(newer.starts_with(&fields), "{name}");
        if !fields[0].starts_with("size:") {
            assert_eq!(*newer, fields, "{name}");
        }
    }
    assert!(c_functions(&old).is_subset(&c_functions(&new)));
}
