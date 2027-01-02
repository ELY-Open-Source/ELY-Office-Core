use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub enum Cover {
    Targets(&'static [&'static str]),
    // The file with tests of the crate itself, relative to the crates folder.
    Suite(&'static str),
    // Reached only through the listed targets. The reason says why it has none of its own.
    Exempt(&'static str),
}
use Cover::{Exempt, Suite, Targets};

const OFFICE: &[&str] = &[
    "docx", "dotx", "docm", "xlsx", "xltx", "xlsm", "pptx", "potx", "ppsx", "pptm", "odt", "ott",
    "ods", "ots", "odp", "otp", "doc", "xls", "ppt", "rtf", "txt",
];
const BOOKS: &[&str] = &["xlsx", "xltx", "ods", "ots"];
const SEALED: &[&str] = &["encrypted-ooxml", "encrypted-odf"];
const IMAGES: &[&str] = &[
    "image-png",
    "image-gray",
    "image-jpeg",
    "image-gif",
    "image-webp",
    "image-bmp",
    "image-tiff",
    "image-svg",
    "image-emf",
    "image-wmf",
];
const WORKER: Cover = Suite("eoc-worker/src/generated.rs");
const CLI: Cover = Suite("eoc-cli/src/generated.rs");
const FFI: Cover = Suite("eoc-ffi/tests/generated.rs");
const KERNELS: Cover = Suite("eoc-render/src/simd/tests.rs");
const KEYS: Cover = Suite("eoc-io/src/keys.rs");
const VAULT: Cover = Suite("eoc-io/src/recovery/vault.rs");
const STORE: Cover = Suite("eoc/src/recovery/generated.rs");
const RECORDS: Cover = Suite("eoc/src/storage/generated.rs");
const TYPED: &str = "stores a caller-built value without decoding it";
const PROGRAM: &str = "takes the path of the worker program, not document content";
const PIPE: &str = "moves bytes of a pipe between its two ends without reading them";
const BLOCK: &str = "holds bytes that wire.rs reads and the generated worker test sends";
const PLACE: &str = "takes the path of a file or a folder, not its content";
const OUTPUT: &str = "takes bytes that this process encoded";
const LENT: &str = "lends an open file without reading it";
const PROBE: &str = "exists only in builds that test the isolation, and does what its input says";
const HANDED: &str = "hands the bytes to the worker, which opens them in process.rs";
const PIXELS: &str = "takes pixels that this process rendered";
const WIPED: &str = "overwrites bytes without reading them";
const OPTIONS: &str = "reads a fixed structure through raw::input, which the edit test damages";
const SOURCE: &str = "compares the source file with the bytes already read";

// Every row names a function found by scan(). A missing or stale row fails the check.
pub const ENTRIES: &[(&str, Cover)] = &[
    (
        "eoc/src/files.rs::open_embedded_chart",
        Targets(&["chart-embedded"]),
    ),
    ("eoc/src/files.rs::open_bytes", Targets(OFFICE)),
    ("eoc/src/files.rs::open_workbook_bytes", Targets(BOOKS)),
    ("eoc/src/files.rs::open_workbook", Targets(BOOKS)),
    ("eoc/src/files.rs::open_encrypted_bytes", Targets(SEALED)),
    ("eoc/src/files.rs::open", Targets(OFFICE)),
    ("eoc/src/files.rs::open_first", Targets(OFFICE)),
    ("eoc/src/files.rs::open_first_bytes", Targets(OFFICE)),
    ("eoc/src/files.rs::check_source", Exempt(SOURCE)),
    ("eoc/src/lib.rs::add_document", Exempt(TYPED)),
    (
        "eoc-doc/src/spelling/bundle.rs::from_tag",
        Targets(&["labels"]),
    ),
    ("eoc-doc/src/spelling.rs::load", Targets(&["word-list"])),
    (
        "eoc-doc/src/spelling.rs::load_user_words",
        Targets(&["word-list"]),
    ),
    (
        "eoc-io/src/chart/embedded.rs::read_embedded",
        Targets(&["chart-embedded"]),
    ),
    (
        "eoc-io/src/chart/odf/read.rs::read_odf",
        Targets(&["chart-odf"]),
    ),
    (
        "eoc-io/src/chart/ooxml/read.rs::read_ooxml",
        Targets(&["chart-ooxml"]),
    ),
    (
        "eoc-io/src/clipboard.rs::read_html",
        Targets(&["clip-html"]),
    ),
    ("eoc-io/src/clipboard.rs::read_rtf", Targets(&["clip-rtf"])),
    ("eoc-io/src/delimited.rs::detect", Targets(&["csv", "tsv"])),
    ("eoc-io/src/delimited.rs::preview", Targets(&["csv", "tsv"])),
    (
        "eoc-io/src/delimited.rs::preview_file",
        Targets(&["csv", "tsv"]),
    ),
    ("eoc-io/src/encryption.rs::open_bytes", Targets(SEALED)),
    ("eoc-io/src/encryption.rs::open_source", Targets(OFFICE)),
    (
        "eoc-io/src/external.rs::check_workbook_address",
        Exempt("checks the address of a workbook that the host names, and opens nothing"),
    ),
    (
        "eoc-io/src/external.rs::update",
        Targets(&["external-cache"]),
    ),
    ("eoc-io/src/keys.rs::new_digest", KEYS),
    ("eoc-io/src/keys.rs::new_key", KEYS),
    ("eoc-io/src/keys.rs::opens", KEYS),
    ("eoc-io/src/legacy/doc/binary.rs::new", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/fib.rs::parse", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/format.rs::read", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/pieces.rs::read", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/pieces.rs::scan", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/styles.rs::read", Targets(&["doc"])),
    ("eoc-io/src/legacy/doc/text.rs::new", Targets(&["doc"])),
    ("eoc-io/src/legacy/ppt/images.rs::parse", Targets(&["ppt"])),
    ("eoc-io/src/legacy/ppt/records.rs::at", Targets(&["ppt"])),
    ("eoc-io/src/legacy/ppt/records.rs::parse", Targets(&["ppt"])),
    ("eoc-io/src/lib.rs::open", Targets(OFFICE)),
    ("eoc-io/src/lib.rs::open_file", Targets(OFFICE)),
    ("eoc-io/src/loading.rs::check_source", Exempt(SOURCE)),
    ("eoc-io/src/loading.rs::open_first", Targets(OFFICE)),
    ("eoc-io/src/loading.rs::open_first_bytes", Targets(OFFICE)),
    (
        "eoc-io/src/math/mathml.rs::read_mathml",
        Targets(&["mathml"]),
    ),
    ("eoc-io/src/math/omml.rs::read_omml", Targets(&["omml"])),
    ("eoc-io/src/merge.rs::csv", Targets(&["merge-text"])),
    ("eoc-io/src/merge.rs::delimited", Targets(&["merge-text"])),
    ("eoc-io/src/merge.rs::worksheet", Targets(&["merge-sheet"])),
    ("eoc-io/src/probe.rs::probe", Targets(OFFICE)),
    ("eoc-io/src/probe.rs::probe_file", Targets(OFFICE)),
    ("eoc-io/src/repair.rs::repair_copy", Targets(&["repair"])),
    (
        "eoc-io/src/slides/design/catalog.rs::load",
        Targets(&["pptx", "potx", "ppsx", "pptm"]),
    ),
    (
        "eoc-io/src/slides/design/keep.rs::read",
        Exempt("reads a text body of an opened package again when an edit of it is saved"),
    ),
    (
        "eoc-io/src/slides/design/pictured.rs::open",
        Targets(&["pptx", "potx", "ppsx", "pptm"]),
    ),
    (
        "eoc-io/src/slides/media/assets.rs::load",
        Exempt("returns a named part of a container already read"),
    ),
    ("eoc-io/src/stream.rs::open_workbook", Targets(BOOKS)),
    ("eoc-io/src/stream.rs::open_workbook_file", Targets(BOOKS)),
    (
        "eoc-io/src/word/table/look.rs::read",
        Targets(&["docx", "dotx", "docm"]),
    ),
    (
        "eoc-io/src/word/table/styles.rs::read",
        Targets(&["docx", "dotx", "docm"]),
    ),
    (
        "eoc-model/src/document/linked.rs::update_workbook",
        Targets(&["external-cache"]),
    ),
    ("eoc-model/src/document.rs::update_external", Exempt(TYPED)),
    (
        "eoc-model/src/format/decimal.rs::parse_number",
        Targets(&["number-format"]),
    ),
    (
        "eoc-model/src/format/locale.rs::from_tag",
        Targets(&["labels"]),
    ),
    (
        "eoc-model/src/format.rs::display",
        Targets(&["number-format"]),
    ),
    ("eoc-model/src/halves.rs::pieces", Targets(&["halves"])),
    (
        "eoc-model/src/format.rs::parse",
        Targets(&["number-format"]),
    ),
    ("eoc-model/src/lib.rs::record_external", Exempt(TYPED)),
    (
        "eoc-model/src/numbers.rs::from_word",
        Exempt("compares the whole name with a fixed list"),
    ),
    ("eoc-model/src/picture.rs::new", Exempt(TYPED)),
    (
        "eoc-model/src/slide/animation/formula.rs::parse",
        Targets(&["animation-formula"]),
    ),
    (
        "eoc-model/src/slide/animation/path.rs::motion",
        Targets(&["motion-path"]),
    ),
    (
        "eoc-model/src/slide/media.rs::from_link",
        Targets(&["labels"]),
    ),
    (
        "eoc-model/src/slide/media.rs::local",
        Exempt("calls from_link and then checks the kind"),
    ),
    (
        "eoc-model/src/table/annotations/drawn.rs::named",
        Exempt("compares the whole name with a fixed list"),
    ),
    ("eoc-model/src/table/pivot/cache.rs::from_fn", Exempt(TYPED)),
    ("eoc-model/src/table/pivot/cache.rs::new", Exempt(TYPED)),
    (
        "eoc-model/src/table/pivot/cache.rs::unavailable",
        Exempt(TYPED),
    ),
    ("eoc-render/src/image.rs::decode_image", Targets(IMAGES)),
    (
        "eoc-render/src/image.rs::decode_image_with_fonts",
        Targets(IMAGES),
    ),
    ("eoc-render/src/image.rs::detect", Targets(IMAGES)),
    ("eoc-render/src/image.rs::picture_data", Targets(IMAGES)),
    ("eoc-render/src/image.rs::stored_picture", Targets(IMAGES)),
    (
        "eoc-render/src/image/density.rs::picture_density",
        Targets(IMAGES),
    ),
    (
        "eoc-show/src/media.rs::authorize",
        Exempt("keeps media bytes for the host decoder. Captions have their own target"),
    ),
    (
        "eoc-show/src/preflight.rs::probe",
        Exempt("passes media bytes to the host decoder. Captions have their own target"),
    ),
    ("eoc-table/src/formula/bar.rs::new", Targets(&["formula"])),
    (
        "eoc-table/src/formula/bar.rs::with_notation",
        Targets(&["formula"]),
    ),
    (
        "eoc-table/src/formula/notation.rs::read",
        Targets(&["formula"]),
    ),
    (
        "eoc-table/src/formula/open.rs::from_open_formula",
        Targets(&["open-formula"]),
    ),
    (
        "eoc-table/src/formula/open.rs::to_open_formula",
        Targets(&["formula", "open-formula"]),
    ),
    (
        "eoc-table/src/formula/reference.rs::shift",
        Targets(&["formula"]),
    ),
    (
        "eoc-table/src/formula/storage.rs::from_excel_formula",
        Targets(&["formula"]),
    ),
    (
        "eoc-table/src/formula/reference.rs::transpose",
        Targets(&["formula"]),
    ),
    (
        "eoc-table/src/formula/storage.rs::to_excel_formula",
        Targets(&["formula"]),
    ),
    ("eoc-table/src/formula.rs::parse", Targets(&["formula"])),
    (
        "eoc-table/src/pivot/calculated.rs::new",
        Targets(&["pivot-formula"]),
    ),
    (
        "eoc-table/src/pivot/grouping.rs::date_pattern",
        Targets(&["labels"]),
    ),
    ("eoc-text/src/fonts.rs::add_embedded", Targets(&["font"])),
    ("eoc-text/src/fonts.rs::add_embedded_as", Targets(&["font"])),
    ("eoc-text/src/fonts/scan.rs::discover", Targets(&["font"])),
    ("eoc-text/src/fonts.rs::load_file", Targets(&["font"])),
    ("eoc-text/src/lib.rs::boundaries", Targets(&["search"])),
    ("eoc-text/src/lib.rs::boundary", Targets(&["search"])),
    (
        "eoc-text/src/lib.rs::navigate",
        Exempt("moves within text by the boundaries that search covers"),
    ),
    (
        "eoc-text/src/lib.rs::snap",
        Exempt("moves within text by the boundaries that search covers"),
    ),
    ("eoc-text/src/search.rs::new", Targets(&["search"])),
    ("eoc-worker/src/client.rs::start", Exempt(PROGRAM)),
    ("eoc-worker/src/host.rs::give_clip", WORKER),
    ("eoc/src/clip/package.rs::unpack_clip", Targets(&["clip"])),
    ("eoc/src/desk/form.rs::check", CLI),
    ("eoc/src/desk/form.rs::read", FFI),
    ("eoc-worker/src/launch.rs::prepare", Exempt(PROGRAM)),
    ("eoc-worker/src/resident.rs::new", Exempt(PROGRAM)),
    (
        "eoc-worker/src/windows.rs::verify_client",
        Exempt("checks a handle opened by this process"),
    ),
    ("eoc-worker/src/wire.rs::read", WORKER),
    ("eoc-worker/src/wire.rs::take", WORKER),
    (
        "eoc/src/documents.rs::new",
        Exempt("keeps a credential for encryption.rs, which has its own targets"),
    ),
    ("eoc/src/documents.rs::open_bytes", Targets(OFFICE)),
    (
        "eoc/src/documents.rs::open_file",
        Exempt("runs Package::open_source, which the file read covers"),
    ),
    ("eoc/src/documents.rs::attach_opened", Targets(OFFICE)),
    ("eoc/src/file_state.rs::observe_source", Exempt(SOURCE)),
    (
        "eoc-cli/src/edit.rs::save_copy",
        Exempt("passes a key to the encryption writer"),
    ),
    (
        "eoc-cli/src/input.rs::new",
        Exempt("opens the file with Engine::open_bytes"),
    ),
    ("eoc-cli/src/manifest.rs::actions", CLI),
    ("eoc-cli/src/manifest.rs::read", CLI),
    ("eoc-cli/src/playback.rs::read", CLI),
    ("eoc-cli/src/playback.rs::from_members", CLI),
    ("eoc-cli/src/store.rs::sha256", Exempt("hashes the bytes")),
    ("eoc-cli/src/strict.rs::read", CLI),
    ("eoc-cli/src/strict.rs::typed", CLI),
    ("eoc-model/src/memory/scope.rs::intern", Exempt(TYPED)),
    ("eoc-model/src/memory/scope.rs::hold", Exempt(TYPED)),
    ("eoc-model/src/memory/scope.rs::recycle", Exempt(TYPED)),
    ("eoc-model/src/memory.rs::of", Exempt("hashes the bytes")),
    ("eoc-render/src/cpu.rs::tile", Exempt(PIXELS)),
    (
        "eoc-show/src/media/format.rs::inspect",
        Targets(&["media-container"]),
    ),
    (
        "eoc-show/src/media/reel.rs::new",
        Exempt("keeps media bytes that preflight has inspected"),
    ),
    (
        "eoc-show/src/media/video.rs::new",
        Exempt("checks the size of a frame from the host decoder"),
    ),
    (
        "eoc-show/src/media.rs::authorize_sound",
        Exempt("keeps media bytes for the host decoder"),
    ),
    (
        "eoc-show/src/session/record.rs::decode",
        Targets(&["show-checkpoint"]),
    ),
    ("eoc-worker/src/block.rs::adopt", Exempt(BLOCK)),
    ("eoc-worker/src/block.rs::append", Exempt(BLOCK)),
    (
        "eoc-worker/src/client.rs::frame",
        Exempt("sends a payload built by the client"),
    ),
    (
        "eoc-worker/src/client.rs::share",
        Exempt("sends a payload built by the client"),
    ),
    (
        "eoc-worker/src/client.rs::download",
        Exempt("sends a payload built by the client"),
    ),
    (
        "eoc-worker/src/client.rs::request_download",
        Exempt("sends a payload built by the client"),
    ),
    (
        "eoc-worker/src/codec.rs::bytes",
        Exempt("writes a value into a payload"),
    ),
    ("eoc-worker/src/events.rs::decode", WORKER),
    ("eoc-worker/src/frames.rs::decode", WORKER),
    ("eoc-worker/src/frames.rs::damage", Exempt(PIXELS)),
    ("eoc-worker/src/resources.rs::store", WORKER),
    ("eoc-worker/src/resources.rs::wipe", Exempt(WIPED)),
    ("eoc-worker/src/unix.rs::read", Exempt(PIPE)),
    ("eoc-worker/src/unix.rs::write", Exempt(PIPE)),
    ("eoc-worker/src/windows.rs::complete", Exempt(PIPE)),
    ("eoc-worker/src/windows.rs::new", Exempt(PIPE)),
    ("eoc-worker/src/windows.rs::read", Exempt(PIPE)),
    ("eoc-worker/src/windows.rs::write", Exempt(PIPE)),
    (
        "eoc-worker/src/windows.rs::grant",
        Exempt("shares a handle opened by this process"),
    ),
    ("eoc-render/src/simd.rs::find_any", KERNELS),
    ("eoc-render/src/simd.rs::utf8", KERNELS),
    ("eoc-render/src/simd.rs::blend", KERNELS),
    ("eoc-render/src/simd.rs::cover", KERNELS),
    ("eoc-render/src/simd.rs::premultiply", KERNELS),
    ("eoc-render/src/simd.rs::straighten", KERNELS),
    ("eoc-render/src/simd.rs::swap_red_blue", KERNELS),
    ("eoc-render/src/simd.rs::digits", KERNELS),
    ("eoc-ffi/src/document.rs::eoc_probe", FFI),
    ("eoc-ffi/src/document.rs::eoc_document_open", FFI),
    ("eoc-ffi/src/document.rs::eoc_document_edit", FFI),
    ("eoc-ffi/src/operation.rs::eoc_document_apply", FFI),
    ("eoc-ffi/src/operation.rs::eoc_document_items", FFI),
    ("eoc-ffi/src/document.rs::eoc_document_refresh_pivot", FFI),
    ("eoc-ffi/src/document.rs::eoc_document_undo", FFI),
    ("eoc-ffi/src/document.rs::eoc_document_redo", FFI),
    ("eoc-ffi/src/snapshot.rs::eoc_snapshot_text", FFI),
    (
        "eoc-ffi/src/document.rs::eoc_document_open_async",
        Exempt(OPTIONS),
    ),
    (
        "eoc-ffi/src/document.rs::eoc_document_recalculate_async",
        Exempt(OPTIONS),
    ),
    ("eoc-ffi/src/engine.rs::eoc_engine_create", Exempt(OPTIONS)),
    (
        "eoc-ffi/src/engine.rs::eoc_engine_subscribe",
        Exempt(OPTIONS),
    ),
    ("eoc-ffi/src/view.rs::eoc_view_frame", Exempt(OPTIONS)),
    ("eoc-ffi/src/worker.rs::eoc_worker_start", Exempt(OPTIONS)),
    (
        "eoc-ffi/src/document.rs::eoc_document_add_font",
        Exempt("passes the bytes to Fonts::add_embedded, which has a target"),
    ),
    (
        "eoc-ffi/src/document.rs::eoc_document_set_chart_word",
        Exempt("keeps a checked text and reads nothing from it"),
    ),
    ("eoc-ffi/src/snapshot.rs::eoc_snapshot_cell", FFI),
    ("eoc-ffi/src/view.rs::eoc_view_select", FFI),
    ("eoc-ffi/src/view.rs::eoc_view_select_text", FFI),
    ("eoc-ffi/src/view.rs::eoc_view_type_text", FFI),
    ("eoc-ffi/src/view.rs::eoc_view_delete_text", FFI),
    (
        "eoc-ffi/src/view.rs::eoc_frame_paint",
        Exempt("reads one rectangle and compares it with the frame"),
    ),
    (
        "eoc-ffi/src/worker.rs::eoc_worker_execute",
        Exempt("passes the text to the worker, whose own test covers it"),
    ),
    ("eoc-ffi/src/quota.rs::eoc_engine_quotas_set", FFI),
    ("eoc-ffi/src/find.rs::eoc_document_find_async", FFI),
    ("eoc-ffi/src/find.rs::eoc_document_replace_async", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_action", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_move_caret", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_copy_text", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_paste_text", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_begin_composition", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_update_composition", FFI),
    ("eoc-ffi/src/input.rs::eoc_view_commit_composition", FFI),
    ("eoc-ffi/src/worker/input.rs::eoc_worker_view_action", FFI),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_move_caret",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_copy_text",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_paste_text",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_begin_composition",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_update_composition",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/input.rs::eoc_worker_view_commit_composition",
        FFI,
    ),
    ("eoc-ffi/src/worker/input.rs::eoc_worker_find_async", FFI),
    ("eoc-ffi/src/worker/input.rs::eoc_worker_replace_async", FFI),
    ("eoc-ffi/src/worker/clip.rs::eoc_worker_view_copy", FFI),
    ("eoc-ffi/src/worker/clip.rs::eoc_worker_finish_cut", FFI),
    ("eoc-ffi/src/worker/clip.rs::eoc_worker_hold_clip", FFI),
    (
        "eoc-ffi/src/worker/clip.rs::eoc_worker_view_paste_clip",
        FFI,
    ),
    ("eoc-ffi/src/worker.rs::eoc_worker_open_file", FFI),
    ("eoc-ffi/src/worker.rs::eoc_worker_recover_branch", FFI),
    ("eoc-ffi/src/worker.rs::eoc_worker_save_as", FFI),
    (
        "eoc-ffi/src/worker/background.rs::eoc_worker_open_file_async",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/background.rs::eoc_worker_open_bytes_async",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/background.rs::eoc_worker_save_as_async",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/background.rs::eoc_worker_encode_async",
        FFI,
    ),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_open_bytes", FFI),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_edit", FFI),
    ("eoc-ffi/src/worker/operation.rs::eoc_worker_apply", FFI),
    ("eoc-ffi/src/worker/operation.rs::eoc_worker_items", FFI),
    (
        "eoc-ffi/src/worker/content.rs::eoc_worker_refresh_pivot",
        FFI,
    ),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_object", FFI),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_text", FFI),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_cell", FFI),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_add_font", FFI),
    (
        "eoc-ffi/src/worker/content.rs::eoc_worker_set_chart_word",
        FFI,
    ),
    (
        "eoc-ffi/src/worker/content.rs::eoc_worker_recalculate_async",
        FFI,
    ),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_encode", FFI),
    ("eoc-ffi/src/worker/content.rs::eoc_worker_mark_saved", FFI),
    (
        "eoc-ffi/src/worker/view.rs::eoc_worker_view_set_viewport",
        FFI,
    ),
    ("eoc-ffi/src/worker/view.rs::eoc_worker_view_select", FFI),
    (
        "eoc-ffi/src/worker/view.rs::eoc_worker_view_select_text",
        FFI,
    ),
    ("eoc-ffi/src/worker/view.rs::eoc_worker_view_type_text", FFI),
    (
        "eoc-ffi/src/worker/view.rs::eoc_worker_view_delete_text",
        FFI,
    ),
    ("eoc-ffi/src/worker/view.rs::eoc_worker_view_paint", FFI),
    ("eoc-ffi/src/worker/view.rs::eoc_worker_view_marks", FFI),
    (
        "eoc-io/src/recovery.rs::restore_recovery",
        Targets(&["recovery"]),
    ),
    (
        "eoc-io/src/recovery/vault.rs::name",
        Exempt("hashes the bytes"),
    ),
    ("eoc-io/src/recovery/vault.rs::open", VAULT),
    ("eoc-io/src/recovery/vault.rs::seal", VAULT),
    ("eoc-io/src/recovery/vault.rs::unseal", VAULT),
    ("eoc-io/src/written.rs::check_written", Targets(OFFICE)),
    (
        "eoc-io/src/xml/blocks.rs::parse",
        Targets(&["xlsx", "xltx", "xlsm"]),
    ),
    (
        "eoc-io/src/xml/blocks.rs::split",
        Targets(&["xlsx", "xltx", "xlsm"]),
    ),
    ("eoc-worker/src/block.rs::from", Exempt(BLOCK)),
    ("eoc/src/recovery.rs::at", Exempt(PLACE)),
    ("eoc/src/recovery.rs::open", Exempt(PLACE)),
    ("eoc/src/recovery/blocks.rs::append", STORE),
    ("eoc/src/recovery/blocks.rs::create", STORE),
    ("eoc/src/recovery/blocks.rs::load", STORE),
    ("eoc/src/recovery/blocks.rs::scan", STORE),
    (
        "eoc/src/recovery/blocks.rs::collect",
        Exempt("copies blocks that load has checked"),
    ),
    (
        "eoc/src/recovery/blocks.rs::drop_missing",
        Exempt("compares file sizes"),
    ),
    ("eoc/src/recovery/format.rs::bytes", STORE),
    ("eoc/src/recovery/format.rs::decode", STORE),
    ("eoc/src/recovery/format.rs::encode", STORE),
    ("eoc/src/recovery/format.rs::load", STORE),
    ("eoc/src/recovery/format.rs::raw", STORE),
    (
        "eoc/src/recovery/reader.rs::restore",
        Exempt(
            "passes the streams of checked blocks to Package::restore_recovery, which has a target",
        ),
    ),
    ("eoc/src/storage.rs::copy", Exempt(OUTPUT)),
    ("eoc/src/storage.rs::export", Exempt(OUTPUT)),
    ("eoc/src/storage.rs::recovery_point", Exempt(OUTPUT)),
    ("eoc/src/storage.rs::directory", Exempt(PLACE)),
    ("eoc/src/storage.rs::flush", Exempt(PLACE)),
    ("eoc/src/storage.rs::renamed", Exempt(PLACE)),
    ("eoc/src/storage.rs::path_bytes", STORE),
    ("eoc/src/storage.rs::path_from", STORE),
    ("eoc/src/storage/commit.rs::open", Exempt(PLACE)),
    ("eoc/src/storage/record.rs::create", RECORDS),
    ("eoc/src/storage/session.rs::find_open", Exempt(PLACE)),
    (
        "eoc/src/storage/session.rs::reload",
        Exempt("opens the file again through encryption.rs, which has its own targets"),
    ),
    ("eoc/src/storage/target.rs::existing", Exempt(PLACE)),
    ("eoc/src/storage/target.rs::new_file", Exempt(PLACE)),
    ("eoc/src/storage/target.rs::of", Exempt("hashes the bytes")),
    (
        "eoc/src/storage/target.rs::read",
        Exempt("hashes the bytes"),
    ),
    ("eoc-cli/src/args.rs::read", CLI),
    ("eoc-cli/src/args.rs::ranges", CLI),
    (
        "eoc-cli/src/convert.rs::destination",
        Exempt("joins a folder the user named with a file name of this program"),
    ),
    (
        "eoc-worker/src/windows.rs::server",
        Exempt("opens a pipe name chosen by this process"),
    ),
    (
        "eoc-render/src/scene.rs::new",
        Exempt("checks the size of a picture that the host decoded"),
    ),
    ("eoc-show/src/preview.rs::compose_onto", Exempt(PIXELS)),
    ("eoc-worker/src/files.rs::lend", Exempt(LENT)),
    ("eoc-worker/src/files.rs::open_file", Exempt(LENT)),
    ("eoc-worker/src/files.rs::save_file", Exempt(LENT)),
    ("eoc-worker/src/launch.rs::new", Exempt(PROGRAM)),
    ("eoc-worker/src/probe.rs::answer", Exempt(PROBE)),
    ("eoc-worker/src/probe.rs::decode", Exempt(PROBE)),
    ("eoc-worker/src/process.rs::measure", WORKER),
    ("eoc-worker/src/process.rs::open_document", WORKER),
    ("eoc-worker/src/process.rs::save", WORKER),
    ("eoc-worker/src/process.rs::work", WORKER),
    ("eoc-worker/src/sandbox/unix.rs::grant", Exempt(LENT)),
    ("eoc-worker/src/sandbox/windows.rs::grant", Exempt(LENT)),
    ("eoc-worker/src/spawn.rs::new", Exempt(PROGRAM)),
    ("eoc-worker/src/tasks.rs::decode_limits", WORKER),
    ("eoc-worker/src/tasks.rs::decode_report", WORKER),
    ("eoc-worker/src/tasks.rs::read", WORKER),
    ("eoc-worker/src/tasks.rs::save", Exempt(OUTPUT)),
    ("eoc-worker/src/tasks.rs::store", Exempt(OUTPUT)),
    ("eoc-io/src/loading.rs::check_credential", Targets(SEALED)),
    ("eoc-worker/src/codec.rs::push_bytes", Exempt(OUTPUT)),
    (
        "eoc-worker/src/desk.rs::message",
        Exempt("sends a payload built by the client"),
    ),
    ("eoc-worker/src/desk.rs::open_data", Exempt(HANDED)),
    ("eoc-worker/src/desk.rs::font_data", Exempt(HANDED)),
    ("eoc-worker/src/host.rs::attach_font", Targets(&["font"])),
    ("eoc/src/desk.rs::add_font", Targets(&["font"])),
    ("eoc/src/desk/screen.rs::paint", Exempt(PIXELS)),
    ("eoc-worker/src/desk.rs::paint", Exempt(PIXELS)),
    (
        "eoc-worker/src/client.rs::picture",
        Exempt("sends a payload built by the client"),
    ),
    ("eoc-worker/src/desk.rs::read", WORKER),
    ("eoc-worker/src/host.rs::open", Targets(OFFICE)),
    ("eoc-worker/src/instance/custody.rs::open", Exempt(PLACE)),
    (
        "eoc-worker/src/instance/custody.rs::open_file",
        Exempt(PLACE),
    ),
    (
        "eoc-worker/src/instance/custody.rs::open_untitled",
        Exempt(HANDED),
    ),
    (
        "eoc-worker/src/instance/custody.rs::open_untitled_protected",
        Exempt(HANDED),
    ),
    (
        "eoc-worker/src/instance/custody.rs::open_loose",
        Exempt(HANDED),
    ),
    (
        "eoc-worker/src/instance/custody.rs::packed",
        Exempt("keeps the bytes of a document without reading them"),
    ),
    (
        "eoc-worker/src/instance/custody.rs::attach_font",
        Exempt(HANDED),
    ),
    ("eoc-worker/src/instance/custody.rs::pin", Exempt(PLACE)),
    ("eoc-worker/src/persist.rs::capture", WORKER),
    ("eoc-worker/src/persist.rs::decode", WORKER),
    ("eoc-worker/src/persist.rs::encode", WORKER),
    ("eoc-worker/src/persist.rs::mark_saved", WORKER),
    ("eoc-worker/src/persist.rs::rebuild", Exempt(HANDED)),
    ("eoc-worker/src/persist.rs::stream", Exempt(OUTPUT)),
    ("eoc-worker/src/typed.rs::decode", WORKER),
    ("eoc/src/recovery/log.rs::receive", STORE),
    ("eoc/src/recovery/transfer.rs::restore_packed", STORE),
    (
        "eoc/src/storage.rs::from_worker",
        Exempt("writes bytes that the worker encoded and checked"),
    ),
    (
        "eoc/src/storage/held.rs::new",
        Exempt("keeps a locked file without reading it"),
    ),
    ("eoc/src/storage/record.rs::plan", RECORDS),
    (
        "eoc-io/src/recovery/vault.rs::of_host",
        Exempt("keeps a credential without reading it"),
    ),
    ("eoc-worker/src/files.rs::open_lent", Exempt(LENT)),
    ("eoc-worker/src/files.rs::open_protected_file", Exempt(LENT)),
    (
        "eoc-worker/src/instance/custody.rs::open_owned",
        Exempt(PLACE),
    ),
    (
        "eoc-worker/src/instance/custody.rs::open_protected_file",
        Exempt(PLACE),
    ),
    ("eoc/src/recovery/transfer.rs::pack", STORE),
    (
        "eoc-model/src/format/entry.rs::text_number",
        Targets(&["number-format"]),
    ),
    ("eoc-worker/src/client.rs::launch", Exempt(PROGRAM)),
    ("eoc-worker/src/files.rs::grant", Exempt(LENT)),
];

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name == "tests" || name.ends_with("_tests") || name == "generated" {
            continue;
        }
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

fn product(text: &str) -> String {
    let code: Vec<_> = text
        .lines()
        .map(|line| line.split("//").next().unwrap())
        .collect();
    let end = code
        .iter()
        .enumerate()
        .position(|(at, line)| {
            line.trim() == "#[cfg(test)]"
                && code.get(at + 1).is_some_and(|next| {
                    next.trim_start().starts_with("mod ") && next.trim_end().ends_with('{')
                })
        })
        .unwrap_or(code.len());
    code[..end].join("\n")
}

fn parenthesized(text: &str) -> Option<(&str, &str)> {
    let mut angle = 0i32;
    let mut start = None;
    let mut depth = 0;
    let mut previous = ' ';
    for (at, c) in text.char_indices() {
        match c {
            '<' if start.is_none() => angle += 1,
            '>' if start.is_none() && previous != '-' => angle -= 1,
            '(' if start.is_some() || angle == 0 => {
                start.get_or_insert(at);
                depth += 1;
            }
            ')' if start.is_some() => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[start? + 1..at], &text[at + 1..]));
                }
            }
            _ => {}
        }
        previous = c;
    }
    None
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
}

fn accepts_external_input(name: &str, params: &str, result: &str) -> bool {
    let has = |word: &str| words(params).any(|found| found == word);
    if params.contains("[u8]")
        || params.contains("Vec<u8>")
        || ["File", "Source", "Path", "Read"].into_iter().any(has)
    {
        return true;
    }
    let text = ["str", "String", "Cow"].into_iter().any(has);
    let reader = [
        "read", "parse", "load", "open", "import", "decode", "detect", "probe", "from_",
    ]
    .iter()
    .any(|verb| name.starts_with(verb));
    let context = params.contains("&mut")
        || [
            "self", "Snapshot", "Model", "Package", "Node", "Opc", "ObjectId",
        ]
        .into_iter()
        .any(has);
    let returns = words(result).any(|word| matches!(word, "Result" | "Option" | "Boundary"));
    text && returns && (reader || !context)
}

pub fn scan() -> Vec<String> {
    let crates = root().join("crates");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        sources(&entry.unwrap().path().join("src"), &mut files);
    }
    let mut found = Vec::new();
    for path in files {
        let relative = path
            .strip_prefix(&crates)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        let code = product(&std::fs::read_to_string(&path).unwrap());
        // The worker decodes frames from another process in functions that are not public.
        let private = relative.starts_with("eoc-worker/");
        for (at, _) in code.match_indices("fn ") {
            let before = code[..at].rsplit('\n').next().unwrap();
            let public = before
                .trim_start()
                .strip_prefix("pub ")
                .is_some_and(|rest| matches!(rest, "" | "const " | "async "));
            let exported = before.ends_with(r#"extern "C" "#);
            let declared = before.trim().is_empty()
                || before.trim_start().starts_with("pub")
                || before.trim() == "const";
            if !(public || exported || private && declared) {
                continue;
            }
            let rest = &code[at + 3..];
            let name = words(rest).next().unwrap();
            let (params, after) = parenthesized(&rest[name.len()..])
                .unwrap_or_else(|| panic!("{relative}::{name} has no parameter list"));
            let result = after.split(['{', ';']).next().unwrap();
            if exported && params.contains("*const") || accepts_external_input(name, params, result)
            {
                found.push(format!("{relative}::{name}"));
            }
        }
        for line in code.lines().filter(|line| line.starts_with("impl")) {
            for kind in [
                "FromStr for",
                "TryFrom<&[u8]>",
                "TryFrom<&str>",
                "TryFrom<String>",
            ] {
                if line.contains(kind) {
                    found.push(format!("{relative}::{line}"));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

pub fn problems(found: &[String], rows: &[(&str, Cover)], targets: &[&str]) -> Vec<String> {
    let mut known = BTreeMap::new();
    let mut out = Vec::new();
    for (entry, cover) in rows {
        if known.insert(*entry, cover).is_some() {
            out.push(format!("{entry} is listed twice"));
        }
        if !found.iter().any(|name| name == entry) {
            out.push(format!("{entry} no longer exists"));
        }
        if let Suite(file) = cover
            && !root().join("crates").join(file).is_file()
        {
            out.push(format!("{entry} names the missing test {file}"));
        }
        if let Targets(names) = cover {
            for name in names.iter().filter(|name| !targets.contains(name)) {
                out.push(format!("{entry} names the missing target {name}"));
            }
        }
    }
    for entry in found
        .iter()
        .filter(|entry| !known.contains_key(entry.as_str()))
    {
        out.push(format!(
            "{entry} reads external input and has no fuzz target"
        ));
    }
    out
}
