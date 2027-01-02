//! Compiles real clients and runs them against the static and the dynamic library.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Language, Link, builds, compile, output, rejected, run, scratch};
use eoc::{DocumentApp, SaveTarget, Session};

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/c")
        .join(name)
}

fn encrypted(folder: &Path) -> PathBuf {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let plain = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
    let params = msoffice_crypto::EncryptParams {
        spin_count: 1000,
        ..Default::default()
    };
    let bytes = msoffice_crypto::encrypt_ooxml_with_params(&plain, "test-only", params).unwrap();
    let path = folder.join("encrypted.docx");
    fs::write(&path, bytes).unwrap();
    path
}

fn check_client(link: Link) {
    let folder = scratch(&format!("client-{link:?}"));
    let program = compile(&folder, &source("client.c"), "include", Language::C, link);
    // A copy under another name is a second library in the same process.
    let library = &builds().dynamic_library;
    let other = folder
        .join("other")
        .with_extension(library.extension().unwrap());
    fs::copy(library, &other).unwrap();
    let file = folder.join("client.docx");
    let font =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fonts/Latn/font.ttf");
    let printed = output(
        &program,
        &[&builds().worker, &other, &encrypted(&folder), &file, &font],
    );
    assert!(printed.ends_with("done\n"), "{printed}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_c_client_uses_the_static_library() {
    check_client(Link::Static);
}

#[test]
fn a_c_client_uses_the_dynamic_library() {
    check_client(Link::Dynamic);
}

#[test]
fn a_c_program_runs_operations_of_every_group_in_this_process_and_in_a_worker() {
    for link in [Link::Static, Link::Dynamic] {
        let folder = scratch(&format!("operations-{link:?}"));
        let program = compile(
            &folder,
            &source("operations.c"),
            "include",
            Language::C,
            link,
        );
        assert_eq!(output(&program, &[&builds().worker, &folder]), "done\n");
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn a_client_of_the_older_header_runs_with_both_libraries() {
    for link in [Link::Static, Link::Dynamic] {
        let folder = scratch(&format!("old-{link:?}"));
        let program = compile(
            &folder,
            &source("old_client.c"),
            "tests/c/v1_0",
            Language::C,
            link,
        );
        assert_eq!(output(&program, &[]), "done\n");
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn a_cpp_exception_ends_the_subscription_or_the_process_but_never_crosses_the_library() {
    for link in [Link::Static, Link::Dynamic] {
        let folder = scratch(&format!("cpp-{link:?}"));
        let program = compile(
            &folder,
            &source("exceptions.cpp"),
            "include",
            Language::Cpp,
            link,
        );
        assert_eq!(output(&program, &[]), "done\n");
        let ended = run(&program, &[Path::new("escape")]);
        assert!(!ended.status.success());
        let printed = String::from_utf8(ended.stdout).unwrap().replace('\r', "");
        assert_eq!(
            printed,
            "throwing\n",
            "{}",
            String::from_utf8_lossy(&ended.stderr)
        );
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn a_cpp_callback_that_may_throw_does_not_compile() {
    let folder = scratch("unguarded");
    let printed = rejected(&folder, &source("unguarded.cpp"), "include", Language::Cpp);
    assert!(
        printed.contains("noexcept") || printed.contains("eoc_event_fn"),
        "{printed}"
    );
    fs::remove_dir_all(folder).unwrap();
}
