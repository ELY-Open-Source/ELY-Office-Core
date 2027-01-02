#![allow(non_camel_case_types)]

pub use std::ffi::{c_char, c_void};

pub const EOC_ABI_VERSION: u32 = 0x0001_0001;
pub const EOC_STRUCT_VERSION: u32 = 1;
pub const EOC_NO_INDEX: u32 = u32::MAX;
pub const EOC_WAIT_FOREVER: u32 = u32::MAX;

pub const EOC_OK: eoc_status = 0;
pub const EOC_UNSUPPORTED: eoc_status = 1;
pub const EOC_CORRUPT: eoc_status = 2;
pub const EOC_PASSWORD_REQUIRED: eoc_status = 3;
pub const EOC_INVALID_PASSWORD: eoc_status = 4;
pub const EOC_PROTECTION_UNAVAILABLE: eoc_status = 5;
pub const EOC_READ_ONLY: eoc_status = 6;
pub const EOC_STALE_REVISION: eoc_status = 7;
pub const EOC_CONFLICT: eoc_status = 8;
pub const EOC_COMMIT_UNKNOWN: eoc_status = 9;
pub const EOC_INVALID_HANDLE: eoc_status = 10;
pub const EOC_VERSION_MISMATCH: eoc_status = 11;
pub const EOC_CALCULATION_FAILED: eoc_status = 12;
pub const EOC_LOSSY_SAVE: eoc_status = 13;
pub const EOC_RESOURCE_LIMIT: eoc_status = 14;
pub const EOC_CANCELLED: eoc_status = 15;
pub const EOC_DEVICE_LOST: eoc_status = 16;
pub const EOC_IO_ERROR: eoc_status = 17;
pub const EOC_INTERNAL_ERROR: eoc_status = 18;
pub const EOC_INVALID_ARGUMENT: eoc_status = 19;
pub const EOC_PENDING: eoc_status = 20;
pub const EOC_UNSAVED: eoc_status = 21;

pub const EOC_COMMIT_NONE: u32 = 0;
pub const EOC_COMMIT_MAYBE: u32 = 1;

pub const EOC_FEATURE_DOCUMENTS: u32 = 1;
pub const EOC_FEATURE_VIEWS: u32 = 2;
pub const EOC_FEATURE_CPU_TILES: u32 = 4;
pub const EOC_FEATURE_CALCULATION: u32 = 8;
pub const EOC_FEATURE_WORKERS: u32 = 16;

pub const EOC_BACKEND_CPU: u32 = 1;

pub const EOC_APP_DOC: u32 = 1;
pub const EOC_APP_TABLE: u32 = 2;
pub const EOC_APP_SHOW: u32 = 3;

pub const EOC_INPUT_DOCUMENT: u32 = 1;
pub const EOC_INPUT_TEMPLATE: u32 = 2;
pub const EOC_INPUT_IMPORT: u32 = 3;
pub const EOC_INPUT_SLIDESHOW: u32 = 4;
pub const EOC_INPUT_MACRO_ENABLED: u32 = 5;

pub const EOC_FORMAT_DOCX: u32 = 1;
pub const EOC_FORMAT_XLSX: u32 = 2;
pub const EOC_FORMAT_PPTX: u32 = 3;
pub const EOC_FORMAT_ODT: u32 = 4;
pub const EOC_FORMAT_ODS: u32 = 5;
pub const EOC_FORMAT_ODP: u32 = 6;
pub const EOC_FORMAT_DOC: u32 = 7;
pub const EOC_FORMAT_XLS: u32 = 8;
pub const EOC_FORMAT_PPT: u32 = 9;
pub const EOC_FORMAT_RTF: u32 = 10;
pub const EOC_FORMAT_TXT: u32 = 11;
pub const EOC_FORMAT_CSV: u32 = 12;
pub const EOC_FORMAT_TSV: u32 = 13;

pub const EOC_VARIANT_DEFAULT: u32 = 0;
pub const EOC_VARIANT_OOXML_STRICT: u32 = 1;
pub const EOC_VARIANT_ODF_1_2: u32 = 2;
pub const EOC_VARIANT_ODF_1_3: u32 = 3;
pub const EOC_VARIANT_ODF_1_4_EXTENDED: u32 = 4;

pub const EOC_SOURCE_BYTES: u32 = 0;
pub const EOC_SOURCE_FILE: u32 = 1;

pub const EOC_TARGET_OBJECT: u32 = 0;
pub const EOC_TARGET_CELL: u32 = 1;

pub const EOC_OBJECT_PARAGRAPH: u32 = 1;
pub const EOC_OBJECT_TABLE: u32 = 2;
pub const EOC_OBJECT_CHART: u32 = 3;
pub const EOC_OBJECT_EQUATION: u32 = 4;
pub const EOC_OBJECT_DRAWING: u32 = 5;

pub const EOC_EDIT_INSERT_PARAGRAPH: u32 = 1;
pub const EOC_EDIT_REPLACE_TEXT: u32 = 2;
pub const EOC_EDIT_SET_CELL: u32 = 3;
pub const EOC_EDIT_MOVE_OBJECT: u32 = 4;
pub const EOC_EDIT_REMOVE_OBJECT: u32 = 5;

pub const EOC_VALUE_BLANK: u32 = 0;
pub const EOC_VALUE_TEXT: u32 = 1;
pub const EOC_VALUE_NUMBER: u32 = 2;
pub const EOC_VALUE_BOOLEAN: u32 = 3;
pub const EOC_VALUE_ERROR: u32 = 4;
pub const EOC_VALUE_FORMULA: u32 = 5;

pub const EOC_CELL_INPUT: u32 = 0;
pub const EOC_CELL_CALCULATED: u32 = 1;
pub const EOC_CELL_FILE_CACHE: u32 = 2;
pub const EOC_CELL_STALE: u32 = 3;
pub const EOC_CELL_COMPUTING: u32 = 4;
pub const EOC_CELL_UNCOMPUTED: u32 = 5;
pub const EOC_CELL_FAILED: u32 = 6;

pub const EOC_SAVE_ORIGINAL: u32 = 1;
pub const EOC_SAVE_NEW_FILE: u32 = 2;

pub const EOC_RECALCULATE_CHANGED: u32 = 0;
pub const EOC_RECALCULATE_FULL: u32 = 1;
pub const EOC_RECALCULATE_REBUILD: u32 = 2;

pub const EOC_TASK_OPEN: u32 = 1;
pub const EOC_TASK_SAVE: u32 = 2;
pub const EOC_TASK_RECALCULATE: u32 = 3;

pub const EOC_TASK_QUEUED: u32 = 1;
pub const EOC_TASK_RUNNING: u32 = 2;
pub const EOC_TASK_FINISHED: u32 = 3;

pub const EOC_RESULT_NONE: u32 = 0;
pub const EOC_RESULT_DOCUMENT: u32 = 1;
pub const EOC_RESULT_BUFFER: u32 = 2;
pub const EOC_RESULT_UNCHANGED: u32 = 3;
pub const EOC_RESULT_REVISION: u32 = 4;

pub const EOC_PHASE_INDEX: u32 = 0;
pub const EOC_PHASE_DECODE: u32 = 1;
pub const EOC_PHASE_MODEL: u32 = 2;
pub const EOC_PHASE_ENCODE: u32 = 3;
pub const EOC_PHASE_VERIFY: u32 = 4;

pub const EOC_SELECT_REPLACE: u32 = 0;
pub const EOC_SELECT_EXTEND: u32 = 1;
pub const EOC_SELECT_ADD: u32 = 2;

pub const EOC_DELETE_BACKWARD: u32 = 0;
pub const EOC_DELETE_FORWARD: u32 = 1;

pub const EOC_DRAW_OBJECT: u32 = 1;
pub const EOC_DRAW_PICTURE_PAGE: u32 = 2;
pub const EOC_DRAW_OVERLAY: u32 = 3;

pub const EOC_CHART_WORD_TITLE: u32 = 1;
pub const EOC_CHART_WORD_AXIS_TITLE: u32 = 2;
pub const EOC_CHART_WORD_INCREASE: u32 = 3;
pub const EOC_CHART_WORD_DECREASE: u32 = 4;
pub const EOC_CHART_WORD_TOTAL: u32 = 5;

pub const EOC_HIT_NONE: u32 = 0;
pub const EOC_HIT_OBJECT: u32 = 1;
pub const EOC_HIT_OVERLAY: u32 = 2;

pub const EOC_OVERLAY_CARET: u32 = 1;
pub const EOC_OVERLAY_SELECTION: u32 = 2;
pub const EOC_OVERLAY_COMMENT: u32 = 3;
pub const EOC_OVERLAY_DRAG_HANDLE: u32 = 4;

pub const EOC_PIXEL_RGBA8_SRGB: u32 = 1;

pub const EOC_WORKER_INSERT_PARAGRAPH: u32 = 1;
pub const EOC_WORKER_UNDO: u32 = 2;
pub const EOC_WORKER_REDO: u32 = 3;
pub const EOC_WORKER_INSPECT: u32 = 4;

pub const EOC_EVENT_TASK_PROGRESS: u32 = 1;
pub const EOC_EVENT_TASK_FINISHED: u32 = 2;
pub const EOC_EVENT_DOCUMENT_CHANGED: u32 = 4;
pub const EOC_EVENT_DOCUMENT_CLOSED: u32 = 8;
pub const EOC_EVENT_WORKER_EXITED: u32 = 16;
pub const EOC_EVENT_WORKER_POINT: u32 = 32;
pub const EOC_EVENT_WORKER_SAVED: u32 = 64;
pub const EOC_EVENT_WORKER_UNPROTECTED: u32 = 128;

pub const EOC_RECOVERED_NONE: u32 = 0;
pub const EOC_RECOVERED_FILE: u32 = 1;
pub const EOC_RECOVERED_POINT: u32 = 2;

pub const EOC_SAVE_COMMITTED: u32 = 1;
pub const EOC_SAVE_NOT_COMMITTED: u32 = 2;
pub const EOC_SAVE_IN_PROGRESS: u32 = 3;
pub const EOC_SAVE_UNKNOWN: u32 = 4;

pub type eoc_status = i32;
pub type eoc_handle = u64;
pub type eoc_engine = eoc_handle;
pub type eoc_subscription = eoc_handle;
pub type eoc_buffer = eoc_handle;
pub type eoc_document = eoc_handle;
pub type eoc_snapshot = eoc_handle;
pub type eoc_task = eoc_handle;
pub type eoc_view = eoc_handle;
pub type eoc_frame = eoc_handle;
pub type eoc_worker = eoc_handle;

pub type eoc_event_fn =
    unsafe extern "C-unwind" fn(context: *mut c_void, event: *const eoc_event) -> eoc_status;
pub type eoc_release_fn = unsafe extern "C-unwind" fn(context: *mut c_void);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_bytes {
    pub data: *const u8,
    pub length: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_text {
    pub data: *const c_char,
    pub length: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_revision {
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_target {
    pub object: u64,
    pub row: u32,
    pub column: u32,
    pub kind: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_version_info {
    pub size: u32,
    pub version: u32,
    pub abi_major: u32,
    pub abi_minor: u32,
    pub product: eoc_text,
    pub features: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_error {
    pub size: u32,
    pub version: u32,
    pub status: i32,
    pub commit: u32,
    pub retryable: u32,
    pub edit_index: u32,
    pub object: u64,
    pub row: u32,
    pub column: u32,
    pub key_length: u32,
    pub reserved: u32,
    pub key: [c_char; 64],
    pub expected: u64,
    pub actual: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_engine_options {
    pub size: u32,
    pub version: u32,
    pub task_threads: u32,
    pub max_pending_tasks: u32,
    pub max_input_bytes: u64,
    pub max_tile_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_engine_info {
    pub size: u32,
    pub version: u32,
    pub task_threads: u32,
    pub max_pending_tasks: u32,
    pub max_input_bytes: u64,
    pub backend: u32,
    pub closing: u32,
    pub documents: u32,
    pub subscriptions: u32,
    pub max_tile_bytes: u64,
    pub pending_tasks: u32,
    pub failed_callbacks: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_event {
    pub size: u32,
    pub version: u32,
    pub kind: u32,
    pub status: i32,
    pub sequence: u64,
    pub engine: eoc_engine,
    pub subject: eoc_handle,
    pub document: u64,
    pub previous: eoc_revision,
    pub current: eoc_revision,
    pub phase: u32,
    pub commit: u32,
    pub read_bytes: u64,
    pub written_bytes: u64,
    pub elapsed_ns: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_subscription_options {
    pub size: u32,
    pub version: u32,
    pub events: u32,
    pub reserved: u32,
    pub callback: Option<eoc_event_fn>,
    pub release: Option<eoc_release_fn>,
    pub context: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_probe_info {
    pub size: u32,
    pub version: u32,
    pub app: u32,
    pub input: u32,
    pub format: u32,
    pub variant: u32,
    pub read_only: u32,
    pub extension_conflict: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_open_options {
    pub size: u32,
    pub version: u32,
    pub source: u32,
    pub reserved: u32,
    pub data: *const u8,
    pub length: u64,
    pub credential: *const u8,
    pub credential_length: u64,
    pub file: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_document_info {
    pub size: u32,
    pub version: u32,
    pub app: u32,
    pub input: u32,
    pub format: u32,
    pub variant: u32,
    pub read_only: u32,
    pub modified: u32,
    pub can_undo: u32,
    pub can_redo: u32,
    pub saved_revision: u64,
    pub revision: eoc_revision,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_edit {
    pub size: u32,
    pub version: u32,
    pub kind: u32,
    pub value_kind: u32,
    pub target: eoc_target,
    pub start: u64,
    pub end: u64,
    pub text: *const c_char,
    pub text_length: u64,
    pub number: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_snapshot_info {
    pub size: u32,
    pub version: u32,
    pub revision: eoc_revision,
    pub object_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_object_info {
    pub size: u32,
    pub version: u32,
    pub object: u64,
    pub kind: u32,
    pub reserved: u32,
    pub rows: u32,
    pub columns: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_cell_result {
    pub size: u32,
    pub version: u32,
    pub state: u32,
    pub value_kind: u32,
    pub number: f64,
    pub text: eoc_text,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_recalculate_options {
    pub size: u32,
    pub version: u32,
    pub expected: eoc_revision,
    pub now: f64,
    pub seed: u64,
    pub cell_limit: u64,
    pub command: u32,
    pub parallelism: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_task_info {
    pub size: u32,
    pub version: u32,
    pub kind: u32,
    pub state: u32,
    pub status: i32,
    pub result: u32,
    pub waited_ns: u64,
    pub running_ns: u64,
    pub phase: u32,
    pub checkpoints: u32,
    pub read_bytes: u64,
    pub written_bytes: u64,
    pub revision: eoc_revision,
    pub failed_cells: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_selection {
    pub size: u32,
    pub version: u32,
    pub target: eoc_target,
    pub anchor: u64,
    pub focus: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_viewport {
    pub size: u32,
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub zoom: f64,
    pub system_scale: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub frozen_x: f64,
    pub frozen_y: f64,
    pub angle: i32,
    pub right_to_left: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_draw {
    pub size: u32,
    pub version: u32,
    pub kind: u32,
    pub angle: i32,
    pub object: u64,
    pub rgba: [u8; 4],
    pub page_index: u32,
    pub role: u32,
    pub role_index: u32,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_hit {
    pub size: u32,
    pub version: u32,
    pub object: u64,
    pub kind: u32,
    pub role: u32,
    pub role_index: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_tile {
    pub size: u32,
    pub version: u32,
    pub area: eoc_rect,
    pub stride: u64,
    pub generation: u64,
    pub pixel_format: u32,
    pub premultiplied: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_options {
    pub size: u32,
    pub version: u32,
    pub program: *const c_char,
    pub program_length: u64,
    pub directory: *const c_char,
    pub directory_length: u64,
    pub app: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_info {
    pub size: u32,
    pub version: u32,
    pub process_id: u32,
    pub running: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_state {
    pub size: u32,
    pub version: u32,
    pub document: u64,
    pub revision: u64,
    pub object_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_file_options {
    pub size: u32,
    pub version: u32,
    pub path: *const c_char,
    pub path_length: u64,
    pub credential: *const u8,
    pub credential_length: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_document_info {
    pub size: u32,
    pub version: u32,
    pub document: u64,
    pub revision: u64,
    pub saved_revision: u64,
    pub modified: u32,
    pub read_only: u32,
    pub has_file: u32,
    pub recovered: u32,
    pub unsettled: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct eoc_worker_lost {
    pub size: u32,
    pub version: u32,
    pub branch: [u64; 2],
    pub document: u64,
    pub path: eoc_buffer,
    pub status: i32,
    pub reserved: u32,
}
