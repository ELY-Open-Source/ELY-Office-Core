/* SPDX-License-Identifier: MIT */
/*
 * ELY Office Core, C ABI 1.1.
 *
 * Contract shared by every function:
 *  - Results. EOC_OK means the call took effect. On any other status the outputs are unchanged and
 *    eoc_last_error describes the failure for the calling thread. EOC_PENDING is not a failure.
 *  - Pointers must be aligned and valid for the stated length. A length of 0 allows a null pointer.
 *    Text is UTF-8 with an explicit length and no terminator. Offsets into text count UTF-8 bytes.
 *  - Sized structs start with size and version. Set size to sizeof(the struct) and version to
 *    EOC_STRUCT_VERSION before every call, for outputs too, and zero the rest. Fields are only added at
 *    the end. The library reads and writes no more than size bytes. Fields a shorter struct lacks take
 *    their defaults. Bytes beyond the struct this library knows must be zero on input and are zeroed on
 *    output. On output, size becomes the number of bytes this library knows about, at most the given size.
 *  - Value structs have no size field and never change: eoc_bytes, eoc_text, eoc_revision, eoc_target,
 *    eoc_rect.
 *  - Handles are opaque numbers, never 0 and never reused in the process. A released handle, a handle of
 *    another type and a handle made by another copy of the library return EOC_INVALID_HANDLE. Release
 *    each handle once with the function its section names. Closing an engine releases the handles made
 *    from it, except buffers. Closing a document releases its views.
 *  - Threads. A handle belongs to no thread. Any thread may use any handle, and calls may overlap.
 *    Calls on one view run one after another. The error record belongs to the calling thread.
 *  - Memory. The library frees what it allocates and never frees or keeps caller memory. Inputs are
 *    borrowed until the call returns. Asynchronous calls copy their input before they return.
 *  - Borrowed output stays valid until the handle that lent it is released, also by eoc_engine_close.
 *    Do not release that handle while another thread still reads the data.
 *  - Callbacks run on one thread per engine, one at a time and with no library lock held. They may call
 *    any function here. Inside a callback, unsubscribing and closing do not wait for the callback.
 *  - Exceptions. A Rust panic returns EOC_INTERNAL_ERROR, or EOC_COMMIT_UNKNOWN when an edit may have
 *    been published, and isolates the document it happened in. A callback must return normally: no C++
 *    exception, longjmp or thread exit may leave it. Use eoc::guarded in C++. An exception that leaves a
 *    callback anyway ends the process. A stack overflow, a crash or an abort in this library ends the
 *    calling process too. Work that must survive this belongs in a worker process.
 *  - Unloading. Close every engine before unloading the dynamic library.
 *
 * Define EOC_DYNAMIC before including this file to import from the dynamic library. The static library
 * needs the C runtime DLL (/MD) and these libraries on Windows: advapi32 bcrypt dbghelp kernel32 ntdll
 * userenv ws2_32. On Linux it needs pthread, m and dl.
 */
#ifndef EOC_H
#define EOC_H

#include <stdint.h>

#if defined(_WIN32)
#define EOC_CALL __cdecl
#if defined(EOC_DYNAMIC)
#define EOC_API __declspec(dllimport)
#else
#define EOC_API
#endif
#else
#define EOC_CALL
#define EOC_API
#endif

#if defined(__cplusplus) && (__cplusplus >= 201703L || (defined(_MSVC_LANG) && _MSVC_LANG >= 201703L))
#define EOC_NOEXCEPT noexcept
#else
#define EOC_NOEXCEPT
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* The interface this header describes: major << 16 | minor. */
#define EOC_ABI_VERSION 0x00010001u
#define EOC_STRUCT_VERSION 1u
#define EOC_NO_INDEX 0xffffffffu
#define EOC_WAIT_FOREVER 0xffffffffu

typedef int32_t eoc_status;
enum {
    EOC_OK = 0,
    EOC_UNSUPPORTED = 1,
    EOC_CORRUPT = 2,
    EOC_PASSWORD_REQUIRED = 3,
    EOC_INVALID_PASSWORD = 4,
    EOC_PROTECTION_UNAVAILABLE = 5,
    EOC_READ_ONLY = 6,
    EOC_STALE_REVISION = 7,
    EOC_CONFLICT = 8,
    EOC_COMMIT_UNKNOWN = 9,
    EOC_INVALID_HANDLE = 10,
    EOC_VERSION_MISMATCH = 11,
    EOC_CALCULATION_FAILED = 12,
    EOC_LOSSY_SAVE = 13,
    EOC_RESOURCE_LIMIT = 14,
    EOC_CANCELLED = 15,
    EOC_DEVICE_LOST = 16,
    EOC_IO_ERROR = 17,
    EOC_INTERNAL_ERROR = 18,
    EOC_INVALID_ARGUMENT = 19,
    EOC_PENDING = 20,
    EOC_UNSAVED = 21 /* The document has changes that closing it would lose. Since 1.1. */
};

/* Whether a failed call changed anything. */
enum { EOC_COMMIT_NONE = 0, EOC_COMMIT_MAYBE = 1 };

/* Bits of eoc_version_info.features. */
enum {
    EOC_FEATURE_DOCUMENTS = 1,
    EOC_FEATURE_VIEWS = 2,
    EOC_FEATURE_CPU_TILES = 4,
    EOC_FEATURE_CALCULATION = 8,
    EOC_FEATURE_WORKERS = 16,
    EOC_FEATURE_QUOTAS = 32,
    EOC_FEATURE_FIND = 64,
    EOC_FEATURE_COMPOSITION = 128,
    EOC_FEATURE_CLIPBOARD = 256,
    EOC_FEATURE_OPERATIONS = 512
};

enum { EOC_BACKEND_CPU = 1 };

enum { EOC_APP_DOC = 1, EOC_APP_TABLE = 2, EOC_APP_SHOW = 3 };

enum {
    EOC_INPUT_DOCUMENT = 1,
    EOC_INPUT_TEMPLATE = 2,
    EOC_INPUT_IMPORT = 3,
    EOC_INPUT_SLIDESHOW = 4,
    EOC_INPUT_MACRO_ENABLED = 5
};

enum {
    EOC_FORMAT_DOCX = 1,
    EOC_FORMAT_XLSX = 2,
    EOC_FORMAT_PPTX = 3,
    EOC_FORMAT_ODT = 4,
    EOC_FORMAT_ODS = 5,
    EOC_FORMAT_ODP = 6,
    EOC_FORMAT_DOC = 7,
    EOC_FORMAT_XLS = 8,
    EOC_FORMAT_PPT = 9,
    EOC_FORMAT_RTF = 10,
    EOC_FORMAT_TXT = 11,
    EOC_FORMAT_CSV = 12,
    EOC_FORMAT_TSV = 13
};

/* EOC_VARIANT_DEFAULT is transitional OOXML or ODF 1.4. */
enum {
    EOC_VARIANT_DEFAULT = 0,
    EOC_VARIANT_OOXML_STRICT = 1,
    EOC_VARIANT_ODF_1_2 = 2,
    EOC_VARIANT_ODF_1_3 = 3,
    EOC_VARIANT_ODF_1_4_EXTENDED = 4
};

enum { EOC_SOURCE_BYTES = 0, EOC_SOURCE_FILE = 1 };

enum { EOC_TARGET_OBJECT = 0, EOC_TARGET_CELL = 1 };

enum {
    EOC_OBJECT_PARAGRAPH = 1,
    EOC_OBJECT_TABLE = 2,
    EOC_OBJECT_CHART = 3,
    EOC_OBJECT_EQUATION = 4,
    EOC_OBJECT_DRAWING = 5
};

enum {
    EOC_EDIT_INSERT_PARAGRAPH = 1,
    EOC_EDIT_REPLACE_TEXT = 2,
    EOC_EDIT_SET_CELL = 3,
    EOC_EDIT_MOVE_OBJECT = 4,
    EOC_EDIT_REMOVE_OBJECT = 5
};

enum {
    EOC_VALUE_BLANK = 0,
    EOC_VALUE_TEXT = 1,
    EOC_VALUE_NUMBER = 2,
    EOC_VALUE_BOOLEAN = 3,
    EOC_VALUE_ERROR = 4,
    EOC_VALUE_FORMULA = 5
};

enum {
    EOC_CELL_INPUT = 0,
    EOC_CELL_CALCULATED = 1,
    EOC_CELL_FILE_CACHE = 2,
    EOC_CELL_STALE = 3,
    EOC_CELL_COMPUTING = 4,
    EOC_CELL_UNCOMPUTED = 5,
    EOC_CELL_FAILED = 6
};

enum { EOC_SAVE_ORIGINAL = 1, EOC_SAVE_NEW_FILE = 2 };

enum { EOC_RECALCULATE_CHANGED = 0, EOC_RECALCULATE_FULL = 1, EOC_RECALCULATE_REBUILD = 2 };

enum { EOC_TASK_OPEN = 1, EOC_TASK_SAVE = 2, EOC_TASK_RECALCULATE = 3, EOC_TASK_FIND = 4, EOC_TASK_REPLACE = 5 };

enum { EOC_TASK_QUEUED = 1, EOC_TASK_RUNNING = 2, EOC_TASK_FINISHED = 3 };

enum {
    EOC_RESULT_NONE = 0,
    EOC_RESULT_DOCUMENT = 1,
    EOC_RESULT_BUFFER = 2,
    EOC_RESULT_UNCHANGED = 3,
    EOC_RESULT_REVISION = 4,
    EOC_RESULT_WORKER_DOCUMENT = 5, /* The number of a document in a worker. Since 1.1. */
    EOC_RESULT_MATCHES = 6 /* An eoc_matches handle. Since 1.1. */
};

enum {
    EOC_PHASE_INDEX = 0,
    EOC_PHASE_DECODE = 1,
    EOC_PHASE_MODEL = 2,
    EOC_PHASE_ENCODE = 3,
    EOC_PHASE_VERIFY = 4
};

enum { EOC_SELECT_REPLACE = 0, EOC_SELECT_EXTEND = 1, EOC_SELECT_ADD = 2 };

enum { EOC_DELETE_BACKWARD = 0, EOC_DELETE_FORWARD = 1 };

enum { EOC_DRAW_OBJECT = 1, EOC_DRAW_PICTURE_PAGE = 2, EOC_DRAW_OVERLAY = 3 };

/* Text that a chart shows when its file leaves the wording to the application. Since 1.1. */
enum {
    EOC_CHART_WORD_TITLE = 1,
    EOC_CHART_WORD_AXIS_TITLE = 2,
    EOC_CHART_WORD_INCREASE = 3,
    EOC_CHART_WORD_DECREASE = 4,
    EOC_CHART_WORD_TOTAL = 5
};

/* EOC_HIT_TEXT only comes from eoc_worker_view_hit. Since 1.1. */
enum { EOC_HIT_NONE = 0, EOC_HIT_OBJECT = 1, EOC_HIT_OVERLAY = 2, EOC_HIT_TEXT = 3 };

enum {
    EOC_OVERLAY_CARET = 1,
    EOC_OVERLAY_SELECTION = 2,
    EOC_OVERLAY_COMMENT = 3,
    EOC_OVERLAY_DRAG_HANDLE = 4
};

enum { EOC_PIXEL_RGBA8_SRGB = 1 };

enum {
    EOC_WORKER_INSERT_PARAGRAPH = 1,
    EOC_WORKER_UNDO = 2,
    EOC_WORKER_REDO = 3,
    EOC_WORKER_INSPECT = 4
};

/* Kinds of event, also the bits of eoc_subscription_options.events. */
enum {
    EOC_EVENT_TASK_PROGRESS = 1,
    EOC_EVENT_TASK_FINISHED = 2,
    EOC_EVENT_DOCUMENT_CHANGED = 4,
    EOC_EVENT_DOCUMENT_CLOSED = 8,
    EOC_EVENT_WORKER_EXITED = 16,
    EOC_EVENT_WORKER_POINT = 32,      /* A recovery point was written or failed. Since 1.1. */
    EOC_EVENT_WORKER_SAVED = 64,      /* An automatic save ended. Since 1.1. */
    EOC_EVENT_WORKER_UNPROTECTED = 128 /* Changes have had no recovery point for too long. Since 1.1. */
};

/* Where a document of a worker comes from after a loss. Since 1.1. */
enum {
    EOC_RECOVERED_NONE = 0,
    EOC_RECOVERED_FILE = 1, /* Read from its file again. */
    EOC_RECOVERED_POINT = 2, /* Read from a recovery point, as a copy without a file. */
    EOC_RECOVERED_BYTES = 3  /* Without a file: read from the bytes it was opened from or last stored as. */
};

/* What is known about a save whose result was unknown. Since 1.1. */
enum {
    EOC_SAVE_COMMITTED = 1,
    EOC_SAVE_NOT_COMMITTED = 2,
    EOC_SAVE_IN_PROGRESS = 3,
    EOC_SAVE_UNKNOWN = 4
};

/* What memory holds. TEMPORARY_DISK has a quota of its own and is in no memory total. Since 1.1. */
enum {
    EOC_MEMORY_PACKAGE = 1,
    EOC_MEMORY_MODEL = 2,
    EOC_MEMORY_INDEX = 3,
    EOC_MEMORY_UNDO = 4,
    EOC_MEMORY_SNAPSHOT = 5,
    EOC_MEMORY_SCRATCH = 6,
    EOC_MEMORY_FONTS = 7,
    EOC_MEMORY_TILES = 8,
    EOC_MEMORY_SHARED = 9,
    EOC_MEMORY_QUEUE = 10,
    EOC_MEMORY_DECODE = 11,
    EOC_MEMORY_UPLOAD = 12,
    EOC_MEMORY_GPU = 13,
    EOC_MEMORY_TEMPORARY_DISK = 14
};

/* How far the engine has gone to free memory. A stage includes the ones before it. Since 1.1. */
enum {
    EOC_PRESSURE_NONE = 0,
    EOC_PRESSURE_STOP_PREFETCH = 1,
    EOC_PRESSURE_IDLE_PROCESSES = 2,
    EOC_PRESSURE_OFFSCREEN_TEXTURES = 3,
    EOC_PRESSURE_REBUILDABLE_CACHES = 4,
    EOC_PRESSURE_SMALLER_BATCHES = 5,
    EOC_PRESSURE_TEMPORARY_STORAGE = 6
};

/* Actions that a program offers in its menus. Since 1.1. */
enum {
    EOC_ACTION_UNDO = 1,
    EOC_ACTION_REDO = 2,
    EOC_ACTION_COPY = 3,
    EOC_ACTION_CUT = 4,
    EOC_ACTION_PASTE = 5,
    EOC_ACTION_DELETE_BACKWARD = 6,
    EOC_ACTION_DELETE_FORWARD = 7,
    EOC_ACTION_APPLY_STYLE = 8,
    EOC_ACTION_BOLD = 9,
    EOC_ACTION_ITALIC = 10
};

/* Mixed is available too, and the selected items differ. Since 1.1. */
enum { EOC_ACTION_AVAILABLE = 1, EOC_ACTION_DISABLED = 2, EOC_ACTION_MIXED = 3, EOC_ACTION_READ_ONLY = 4 };

/* Why an action is disabled. Since 1.1. */
enum {
    EOC_REASON_NONE = 0,
    EOC_REASON_NOTHING_TO_UNDO = 1,
    EOC_REASON_NOTHING_TO_REDO = 2,
    EOC_REASON_NO_SELECTION = 3,
    EOC_REASON_EMPTY_SELECTION = 4,
    EOC_REASON_AT_BOUNDARY = 5,
    EOC_REASON_COMPOSING = 6
};

/* Since 1.1. */
enum {
    EOC_MOVE_PREVIOUS = 0,
    EOC_MOVE_NEXT = 1,
    EOC_MOVE_PREVIOUS_WORD = 2,
    EOC_MOVE_NEXT_WORD = 3,
    EOC_MOVE_START = 4,
    EOC_MOVE_END = 5
};

/* Bits of eoc_find_options.flags. Since 1.1. */
enum { EOC_FIND_REGEX = 1, EOC_FIND_CASE_SENSITIVE = 2, EOC_FIND_WHOLE_WORD = 4, EOC_FIND_BACKWARD = 8 };

/* Where to search. Since 1.1. */
enum { EOC_FIND_DOCUMENT = 0, EOC_FIND_TARGET = 1, EOC_FIND_RANGE = 2 };

/* Formats of copied content. PACKAGE is for another document of this library, also in another process. Since 1.1. */
enum { EOC_CLIP_TEXT = 1, EOC_CLIP_HTML = 2, EOC_CLIP_RTF = 3, EOC_CLIP_PICTURE = 4, EOC_CLIP_PACKAGE = 5 };

typedef uint64_t eoc_handle;
typedef eoc_handle eoc_engine;
typedef eoc_handle eoc_subscription;
typedef eoc_handle eoc_buffer;
typedef eoc_handle eoc_document;
typedef eoc_handle eoc_snapshot;
typedef eoc_handle eoc_task;
typedef eoc_handle eoc_view;
typedef eoc_handle eoc_frame;
typedef eoc_handle eoc_worker;
typedef eoc_handle eoc_matches;

typedef struct eoc_bytes {
    const uint8_t *data;
    uint64_t length;
} eoc_bytes;

typedef struct eoc_text {
    const char *data;
    uint64_t length;
} eoc_text;

/* A document state. Edits name the state they start from and fail when it is no longer current. */
typedef struct eoc_revision {
    uint64_t revision;
    uint64_t calculation;
    uint64_t external;
} eoc_revision;

/* An object, or one cell of a table with zero-based row and column. Object numbers are per process. */
typedef struct eoc_target {
    uint64_t object;
    uint32_t row;
    uint32_t column;
    uint32_t kind;
    uint32_t reserved;
} eoc_target;

/* Device pixels. */
typedef struct eoc_rect {
    uint32_t x;
    uint32_t y;
    uint32_t width;
    uint32_t height;
} eoc_rect;

typedef struct eoc_version_info {
    uint32_t size;
    uint32_t version;
    uint32_t abi_major;
    uint32_t abi_minor;
    eoc_text product; /* Valid while the library is loaded. */
    uint64_t features; /* Since 1.1. */
} eoc_version_info;

/* key is a stable ASCII name such as model.stale_revision. object is 0 and edit_index EOC_NO_INDEX when absent. */
typedef struct eoc_error {
    uint32_t size;
    uint32_t version;
    int32_t status;
    uint32_t commit;
    uint32_t retryable;
    uint32_t edit_index;
    uint64_t object;
    uint32_t row;
    uint32_t column;
    uint32_t key_length;
    uint32_t reserved;
    char key[64];
    uint64_t expected; /* Since 1.1. */
    uint64_t actual;   /* Since 1.1. */
} eoc_error;

/*
 * 0 selects the default: 1 thread, 64 tasks, 256 MiB, 256 MiB. task_threads limits the tasks, calculations and
 * calls of the engine that compute at the same time. A call waits for a free thread before queued tasks do.
 */
typedef struct eoc_engine_options {
    uint32_t size;
    uint32_t version;
    uint32_t task_threads; /* At most 64. */
    uint32_t max_pending_tasks;
    uint64_t max_input_bytes;
    uint64_t max_tile_bytes; /* Since 1.1. */
} eoc_engine_options;

typedef struct eoc_engine_info {
    uint32_t size;
    uint32_t version;
    uint32_t task_threads;
    uint32_t max_pending_tasks;
    uint64_t max_input_bytes;
    uint32_t backend;
    uint32_t closing;
    uint32_t documents;
    uint32_t subscriptions;
    uint64_t max_tile_bytes; /* Since 1.1. */
    uint32_t pending_tasks;  /* Since 1.1. */
    uint32_t failed_callbacks; /* Since 1.1. */
} eoc_engine_info;

/*
 * subject is the task, document or worker the event is about. Changes in a worker have the worker. document is the document handle, or the
 * number of the affected document inside a worker. DOCUMENT_CHANGED merges consecutive changes: previous
 * and current are the ends of the merged range. status is the outcome of a finished task, a recovery point or
 * an automatic save, whose version is current. After a worker
 * exit, commit tells whether an edit of that document may have been lost.
 */
typedef struct eoc_event {
    uint32_t size;
    uint32_t version;
    uint32_t kind;
    int32_t status;
    uint64_t sequence;
    eoc_engine engine;
    eoc_handle subject;
    uint64_t document;
    eoc_revision previous;
    eoc_revision current;
    uint32_t phase;
    uint32_t commit;
    uint64_t read_bytes;
    uint64_t written_bytes;
    uint64_t elapsed_ns; /* Since 1.1. Time from the creation of the engine to the event. */
} eoc_event;

/*
 * The event is borrowed until the callback returns. Any status but EOC_OK ends the subscription,
 * whose handle still needs eoc_unsubscribe.
 */
typedef eoc_status(EOC_CALL *eoc_event_fn)(void *context, const eoc_event *event) EOC_NOEXCEPT;
/* Runs exactly once, after the last event callback. The library does not use context afterwards. */
typedef void(EOC_CALL *eoc_release_fn)(void *context) EOC_NOEXCEPT;

typedef struct eoc_subscription_options {
    uint32_t size;
    uint32_t version;
    uint32_t events;
    uint32_t reserved;
    eoc_event_fn callback;
    eoc_release_fn release; /* May be null. */
    void *context;
} eoc_subscription_options;

typedef struct eoc_probe_info {
    uint32_t size;
    uint32_t version;
    uint32_t app;
    uint32_t input;
    uint32_t format;
    uint32_t variant;
    uint32_t read_only;
    uint32_t extension_conflict;
} eoc_probe_info;

/*
 * EOC_SOURCE_BYTES reads data and length. EOC_SOURCE_FILE reads file, the HANDLE or descriptor of a
 * regular file opened for reading. The library duplicates it, so the caller closes its own. Both share one
 * file position. The duplicate and a copy of the credential are kept until EOC_EVENT_DOCUMENT_CLOSED.
 */
typedef struct eoc_open_options {
    uint32_t size;
    uint32_t version;
    uint32_t source;
    uint32_t reserved;
    const uint8_t *data;
    uint64_t length;
    const uint8_t *credential;
    uint64_t credential_length;
    int64_t file;
} eoc_open_options;

typedef struct eoc_document_info {
    uint32_t size;
    uint32_t version;
    uint32_t app;
    uint32_t input;
    uint32_t format;
    uint32_t variant;
    uint32_t read_only;
    uint32_t modified;
    uint32_t can_undo;
    uint32_t can_redo;
    uint64_t saved_revision;
    eoc_revision revision;
} eoc_document_info;

/*
 * INSERT_PARAGRAPH puts text before the paragraph target and gives it the format of that paragraph. A
 * target of zeros puts it at the end, as Enter there does: with the format of the last paragraph, or with
 * the style that follows its style. The operation insert_paragraph_after does so behind any paragraph.
 * REPLACE_TEXT replaces the bytes start to end of target. SET_CELL writes
 * value_kind with text, or number for numbers and booleans. MOVE_OBJECT moves target to position start.
 * REMOVE_OBJECT removes target. Fields an edit does not use must be zero.
 */
typedef struct eoc_edit {
    uint32_t size;
    uint32_t version;
    uint32_t kind;
    uint32_t value_kind;
    eoc_target target;
    uint64_t start;
    uint64_t end;
    const char *text;
    uint64_t text_length;
    double number;
} eoc_edit;

/* What an eoc_field holds. Since 1.1. */
enum {
    EOC_FIELD_NOTHING = 0,
    EOC_FIELD_BOOLEAN = 1,
    EOC_FIELD_INTEGER = 2,
    EOC_FIELD_NUMBER = 3,
    EOC_FIELD_TEXT = 4,
    EOC_FIELD_BYTES = 5,
    EOC_FIELD_LIST = 6,
    EOC_FIELD_RECORD = 7
};

/*
 * One named value of an operation. BOOLEAN and INTEGER use integer, which is 0 or 1 for a boolean. NUMBER uses
 * number. TEXT and BYTES use data with length bytes, and text is UTF-8. LIST and RECORD use data as length
 * eoc_field: the items of a list have no name, the fields of a record have one. Members a kind does not use must be
 * zero. At most 8 lists and records lie inside each other. Since 1.1.
 */
typedef struct eoc_field {
    const char *name;
    uint64_t name_length;
    uint32_t kind;
    uint32_t reserved;
    int64_t integer;
    double number;
    const void *data;
    uint64_t length;
} eoc_field;

/*
 * One change by its name with its fields, as in the manifests of the command eoc edit. An unknown, missing, repeated
 * or mistyped field is refused, and the key of the error names it: operation.field.NAME. A field marked ? may be left
 * out or be NOTHING.
 *
 * OBJECT, SLIDE, STYLE and COMMENT are the numbers that eoc_snapshot_object, eoc_worker_object, eoc_document_items and
 * eoc_worker_items give. Rows, columns and positions of objects count from 0, positions of sheets and slides from 1.
 * EMU are integers, 914400 to an inch. A choice is its name as text, or a record with its name as kind where it has
 * fields of its own.
 *
 * TEXT:       record of object: OBJECT, bytes: list of start and end; for a cell of sheet: OBJECT, cell, bytes
 * cell:       text such as "B2", or a list of row and column
 * range:      text such as "B2:C9", or a list of first row, first column, rows and columns
 * CELL:       record of sheet: OBJECT, cell; RANGE: record of sheet: OBJECT, range. A table of a text document is
 *             named by object instead of sheet
 * VALUE:      NOTHING, BOOLEAN, INTEGER, NUMBER, TEXT, or a record of formula or error, both text
 * COLOR:      text RRGGBB
 * FORMAT:     record of bold?, italic?, hidden?, caps?, small_caps?, rtl?, snap_to_grid?: booleans; font?, language?,
 *             alt_language?: text; size_pt?: number; color?, highlight?, underline_color?: COLOR; spacing?, position?,
 *             kern?, width_percent?, baseline?: integers; script?: baseline, subscript, superscript; strike?: none,
 *             single, double; emphasis?: none, dot, comma, circle, under_dot; ligatures?: record of standard,
 *             contextual, historical, discretional: booleans; underline?: none, single, double,
 *             words, heavy, dotted, dotted_heavy, dash, dash_heavy,
 *             dash_long, dash_long_heavy, dot_dash, dot_dash_heavy, dot_dot_dash, dot_dot_dash_heavy, wavy, wavy_heavy,
 *             wavy_double, accounting, double_accounting
 * FRAME:      record of left_emu, top_emu, width_emu, height_emu; SIZE: record of width_emu, height_emu
 * CROP:       record of left, top, right, bottom in 100000ths of the picture
 * POINT:      list of two EMU, across and down
 *
 * Text and objects
 *   replace_text            target: TEXT, to: text
 *   format_text             target: TEXT of an object, format: FORMAT
 *   insert_paragraph        before?: OBJECT, text; without before at the end
 *   insert_paragraph_after  after: OBJECT, text
 *   remove_object           object: OBJECT
 *   duplicate               object: OBJECT
 *   move_object             object: OBJECT, to: position
 *   protect_part            object: OBJECT, protect: boolean, key?: KEY. A table of an OpenDocument text, or the innermost section
 *                           that holds this block. Only parts that the file has, and only sections take a key
 *   set_paragraph_format    object: OBJECT, format: record of heading_level?: from 1, alignment?: start, center, end,
 *                           justify, distribute
 *   set_style               object: OBJECT, style?: STYLE
 *   insert_style            parent?: STYLE, format: FORMAT
 *   update_style            style: STYLE, parent?: STYLE, format: FORMAT
 *   remove_style            style: STYLE
 *   insert_table            before?: OBJECT, rows, columns
 *   insert_drawing          slide?: SLIDE, frame: FRAME, figure: record of kind: rectangle; ellipse; text_box with text;
 *                           path with even_odd: boolean and segments: list of close, or records of kind move or line with
 *                           to: POINT, quadratic with control, to, cubic with first, second, to; picture with data: bytes
 *                           of its file, crop?: CROP, alt_text: text
 * Comments. created_unix_ms is an integer, and author and text are texts
 *   insert_comment          target: TEXT, or CELL for a note, or record of slide: SLIDE, x_emu, y_emu; author,
 *                           created_unix_ms, text
 *   insert_thread           target: CELL, author, created_unix_ms, text
 *   reply_to_comment        comment: COMMENT, author, created_unix_ms, text, parent?: number of an earlier reply from 0
 *   resolve_comment         comment: COMMENT, resolved: boolean
 *   edit_comment            comment: COMMENT of a slide or of a thread, text
 *   edit_note               comment: COMMENT of a note, text
 *   show_note               comment: COMMENT of a note, visible: boolean
 *   remove_comment          comment: COMMENT
 * Sheets. CELL and RANGE in their own fields, such as sheet, cell, value
 *   set_cell                CELL, value: VALUE
 *   set_range               RANGE, values: list of rows, each a list of VALUE
 *   set_number_format       RANGE, code: text
 *   merge_cells             RANGE
 *   split_cells             CELL
 *   fill_cells              source: RANGE, destination: RANGE
 *   copy_range, move_range  source: RANGE, to: CELL
 *   insert_cut              source: RANGE, before: CELL, axis: rows, columns
 *   sort_rows               RANGE, keys: list of records of column, descending: boolean
 *   set_array_formula       RANGE, formula: text
 *   clear_array_formula     RANGE
 *   resize_sheet            sheet: OBJECT, axis: rows, columns, at, count, change: insert, delete
 *   add_sheet               name: text
 *   rename_sheet            sheet: OBJECT, name: text
 *   copy_sheet              sheet: OBJECT, name: text
 *   move_sheet              sheet: OBJECT, to: position
 *   set_sheet_visibility    sheet: OBJECT, visibility: visible, hidden, very_hidden
 *   protect_sheet           sheet: OBJECT, protect: boolean, key?: KEY
 *   protect_structure       protect: boolean, key?: KEY. The list of sheets, so that none is added, moved or renamed
 *                           KEY is text or bytes of UTF-8. A protection with a key is lifted with that key alone
 *                           (EOC_PASSWORD_REQUIRED, EOC_INVALID_PASSWORD), and a new one takes the key that is given.
 *                           Nothing of a key is kept but what the file format stores. It does not encrypt the file
 *   define_name             sheet?: OBJECT, name: text, source: text of a formula
 *   remove_defined_name     sheet?: OBJECT, name: text
 * Slides. objects is a list of OBJECT on slide: SLIDE
 *   insert_slide            at: position
 *   duplicate_slide         slide: SLIDE
 *   move_slide              slide: SLIDE, to: position
 *   remove_slide            slide: SLIDE
 *   hide_slide              slide: SLIDE, hidden: boolean
 *   set_notes               slide: SLIDE, text
 *   set_slide_size          size: SIZE
 *   resize_slides           size: SIZE, how: fit, fill
 *   set_slide_setup         first_number: integer, notes_size?: SIZE
 *   set_sections            sections: list of records of name: text, first: SLIDE
 *   set_custom_shows        shows: list of records of name: text, slides: list of SLIDE
 *   set_show_setup          kind: presenter, window with scrollbar: boolean, kiosk with restart_ms; pages: all, range
 *                           with first, last?, custom with name; repeat, timings, animations, narration: booleans;
 *                           pause_ms: integer
 *   set_show_action         object: OBJECT, action?: next, previous, first, last, last_viewed, end, custom with name,
 *                           returns: boolean
 *   set_slide_link          object: OBJECT, slide?: SLIDE
 *   set_transition          slide: SLIDE, transition: TRANSITION
 *   set_all_transitions     transition: TRANSITION
 *   set_slide_frame         object: OBJECT that is a table or chart, frame: FRAME
 *   move_objects            slide, objects, by_emu: POINT
 *   align_objects           slide, objects, align: left, center, right, top, middle, bottom, to: selection, slide, first
 *   distribute_objects      slide, objects, axis: horizontal, vertical
 *   match_object_size       slide, objects, size: width, height, both
 *   rotate_objects          slide, objects, angle in 60000ths of a degree, center_emu?: POINT
 *   crop_objects            slide, objects, crop: CROP
 *   order_objects           slide, objects, order: back, backward, forward, front
 *   group_objects           slide, objects
 *   split_groups            slide, objects
 *   connect_objects         start: OBJECT, end: OBJECT
 *
 * TRANSITION: record of effect, duration_ms?, speed?: slow, medium, fast, advance_click?: boolean, advance_after_ms?.
 *             effect: none, fade_smoothly, fade_through_black, cut_through_black, push_left, push_up, cover_left,
 *             uncover_left, wipe_right, split_vertical_out, dissolve, morph with mode: object, word, character, move with
 *             page: push, cover, uncover and direction, reveal with pattern: dissolve, wedge, wipe with edge: direction,
 *             strips with corner: direction, barn with vertical, out, blinds or random_bars with vertical, box, circle,
 *             diamond or plus with out, checkerboard with down, wheel with spokes. direction: left, right, up, down,
 *             up_left, up_right, down_left, down_right
 *
 * What the format of the open document cannot hold is refused with EOC_UNSUPPORTED and the key model.format_loss.NAME,
 * and nothing changes. Documents opened from DOC, XLS, PPT, RTF and text take everything, because they are saved in
 * another format. NAME and where it is refused:
 *   style                                                insert_style, in every format: such a style has no name
 *   drawing                                              DOCX, ODT: every figure except picture
 *   path                                                 PPTX, ODP: every path except one straight line of move and line
 *   position, width_percent, snap_to_grid, emphasis,     PPTX, ODT, ODP: text formats
 *   ligatures
 *   hidden, script                                       PPTX: text formats; baseline raises and lowers text there
 *   baseline                                             DOCX, ODT, ODP: text formats; script raises and lowers it there
 *   right_to_left                                        PPTX, ODT, ODP: text formats
 *   underline_color                                      PPTX: text formats
 *   spacing, kern                                        ODT, ODP: text formats
 *   alt_language                                         DOCX, ODT: text formats
 *   underline                                            DOCX, PPTX, ODT, ODP: accounting, double_accounting
 *   font_size                                            DOCX: sizes that are not half points
 *   font_name, language                                  names that the format cannot write
 *   heading_level                                        DOCX: above 9
 *   alignment                                            ODT: distribute
 *   comment                                              ODP before EOC_VARIANT_DEFAULT: comments on slides
 *   error_value                                          ODS before EOC_VARIANT_DEFAULT: errors entered into a cell
 *   reply, resolved                                      ODT, ODP: comments, except in EOC_VARIANT_ODF_1_4_EXTENDED
 *   very_hidden, number_format                           ODS: visibility, codes with conditions or several sections
 *   transition, advance_click, sections                  ODP: cut_through_black, morph, strips, random_bars, plus and
 *                                                        diagonal moves; slides that differ in advance_click after the
 *                                                        whole step; sections
 *   show_kind, show_pages, show_flags                    ODP: kiosk and scrollbar, an end before the last slide, a show
 *                                                        without animations or narration
 *   show_pause, notes_size, first_number                 PPTX: pause_ms, leaving out notes_size, numbers over 9999
 *
 * Manifests also take bookmark and path in a target and from in replace_text. They need the text of the document before
 * the call, which a worker holds, so they are refused here. Since 1.1.
 */
typedef struct eoc_operation {
    uint32_t size;
    uint32_t version;
    const char *name;
    uint64_t name_length;
    const eoc_field *fields;
    uint64_t count;
} eoc_operation;

/*
 * Lists of numbers for operations. SLIDES are all slides in their order, COMMENTS all comments in the order of their
 * numbers. The others belong to the step that led to this revision, in the order of their numbers, which grow:
 * NEW_OBJECTS were inserted, and CHANGED slides, styles and comments were inserted, changed or removed. Since 1.1.
 */
enum {
    EOC_ITEMS_SLIDES = 1,
    EOC_ITEMS_COMMENTS = 2,
    EOC_ITEMS_NEW_OBJECTS = 3,
    EOC_ITEMS_CHANGED_SLIDES = 4,
    EOC_ITEMS_CHANGED_STYLES = 5,
    EOC_ITEMS_CHANGED_COMMENTS = 6
};

typedef struct eoc_snapshot_info {
    uint32_t size;
    uint32_t version;
    eoc_revision revision;
    uint64_t object_count;
} eoc_snapshot_info;

typedef struct eoc_object_info {
    uint32_t size;
    uint32_t version;
    uint64_t object;
    uint32_t kind;
    uint32_t reserved;
    uint32_t rows;
    uint32_t columns;
} eoc_object_info;

/* text belongs to the snapshot. A value is only current when state is EOC_CELL_INPUT or EOC_CELL_CALCULATED. */
typedef struct eoc_cell_result {
    uint32_t size;
    uint32_t version;
    uint32_t state;
    uint32_t value_kind;
    double number;
    eoc_text text;
} eoc_cell_result;

/* now is the serial date in the date system of the workbook. cell_limit bounds the cells read. */
typedef struct eoc_recalculate_options {
    uint32_t size;
    uint32_t version;
    eoc_revision expected;
    double now;
    uint64_t seed;
    uint64_t cell_limit;
    uint32_t command;
    uint32_t parallelism; /* 0 uses task_threads of the engine, which is also the most that run. */
} eoc_recalculate_options;

/* status and result are only meaningful when state is EOC_TASK_FINISHED. */
typedef struct eoc_task_info {
    uint32_t size;
    uint32_t version;
    uint32_t kind;
    uint32_t state;
    int32_t status;
    uint32_t result;
    uint64_t waited_ns;
    uint64_t running_ns;
    uint32_t phase;
    uint32_t checkpoints;
    uint64_t read_bytes;
    uint64_t written_bytes;
    eoc_revision revision;
    uint64_t failed_cells; /* Since 1.1. Formulas a finished recalculation could not evaluate. */
    uint64_t replaced;     /* Since 1.1. Matches that a finished replacement changed. */
} eoc_task_info;

/* anchor and focus are byte offsets in the text of target. */
typedef struct eoc_selection {
    uint32_t size;
    uint32_t version;
    eoc_target target;
    uint64_t anchor;
    uint64_t focus;
} eoc_selection;

/* Scroll and frozen offsets are EMUs. angle is in 1/60000 degree. */
typedef struct eoc_viewport {
    uint32_t size;
    uint32_t version;
    uint32_t width;
    uint32_t height;
    double zoom;
    double system_scale;
    double scroll_x;
    double scroll_y;
    double frozen_x;
    double frozen_y;
    int32_t angle;
    uint32_t right_to_left;
} eoc_viewport;

/* rgba is not premultiplied. A picture page uses only its alpha. An overlay uses role and the bounds in EMUs. */
typedef struct eoc_draw {
    uint32_t size;
    uint32_t version;
    uint32_t kind;
    int32_t angle;
    uint64_t object;
    uint8_t rgba[4];
    uint32_t page_index;
    uint32_t role;
    uint32_t role_index;
    double left;
    double top;
    double right;
    double bottom;
} eoc_draw;

typedef struct eoc_hit {
    uint32_t size;
    uint32_t version;
    uint64_t object;
    uint32_t kind;
    uint32_t role;
    uint32_t role_index;
    uint32_t reserved;
} eoc_hit;

typedef struct eoc_tile {
    uint32_t size;
    uint32_t version;
    eoc_rect area;
    uint64_t stride;
    uint64_t generation;
    uint32_t pixel_format;
    uint32_t premultiplied;
} eoc_tile;

typedef struct eoc_worker_options {
    uint32_t size;
    uint32_t version;
    const char *program;
    uint64_t program_length;
    const char *directory;
    uint64_t directory_length;
    uint32_t app;
    uint32_t reserved;
} eoc_worker_options;

typedef struct eoc_worker_info {
    uint32_t size;
    uint32_t version;
    uint32_t process_id;
    uint32_t running;
} eoc_worker_info;

typedef struct eoc_worker_state {
    uint32_t size;
    uint32_t version;
    uint64_t document;
    uint64_t revision;
    uint64_t object_count;
} eoc_worker_state;

/* A path is UTF-8. The worker never learns it. credential opens an encrypted file. Since 1.1. */
typedef struct eoc_worker_file_options {
    uint32_t size;
    uint32_t version;
    const char *path;
    uint64_t path_length;
    const uint8_t *credential;
    uint64_t credential_length;
} eoc_worker_file_options;

/* recovered is EOC_RECOVERED_*. unsettled is 1 while the result of a save is not known. Since 1.1. */
typedef struct eoc_worker_document_info {
    uint32_t size;
    uint32_t version;
    uint64_t document;
    eoc_revision revision;
    uint64_t saved_revision;
    uint64_t object_count;
    uint32_t app;
    uint32_t input;
    uint32_t format;
    uint32_t variant;
    uint32_t modified;
    uint32_t read_only;
    uint32_t can_undo;
    uint32_t can_redo;
    uint32_t has_file;
    uint32_t recovered;
    uint32_t unsettled;
    uint32_t reserved;
} eoc_worker_document_info;

/*
 * One document of a process that ended without closing it. branch names it. document is its number when it is
 * open again, and 0 when status tells why it is not. path is a buffer with the UTF-8 path of its file, or 0. Since 1.1.
 */
typedef struct eoc_worker_lost {
    uint32_t size;
    uint32_t version;
    uint64_t branch[2];
    uint64_t document;
    eoc_buffer path;
    int32_t status;
    uint32_t reserved;
} eoc_worker_lost;

/* kind is EOC_HIT_*. offset is a byte offset in the text of target for EOC_HIT_TEXT. Since 1.1. */
typedef struct eoc_worker_hit {
    uint32_t size;
    uint32_t version;
    eoc_target target;
    uint64_t offset;
    uint32_t kind;
    uint32_t reserved;
} eoc_worker_hit;

/*
 * Where a caret or a piece of a selection is, for a program that draws them over the picture. kind is
 * EOC_OVERLAY_CARET or EOC_OVERLAY_SELECTION. corners are x and y of four points in device pixels, clockwise from the
 * start of the text above its line. target is what is selected, and zero for a caret. Since 1.1.
 */
typedef struct eoc_worker_mark {
    uint32_t size;
    uint32_t version;
    eoc_target target;
    double corners[8];
    uint32_t kind;
    uint32_t reserved;
} eoc_worker_mark;

/* targets counts what is selected, ranges only the text selections. composition is 0 when none is active. Since 1.1. */
typedef struct eoc_view_info {
    uint32_t size;
    uint32_t version;
    eoc_revision revision;
    uint64_t targets;
    uint64_t ranges;
    uint64_t composition;
    uint32_t focused;
    uint32_t can_go_back;
} eoc_view_info;

/*
 * EOC_FIND_TARGET searches target, and EOC_FIND_RANGE only its bytes start to end. replacement is used by replacing
 * only. For a regular expression it may name groups as ${1}. Since 1.1.
 */
typedef struct eoc_find_options {
    uint32_t size;
    uint32_t version;
    eoc_revision expected;
    eoc_text pattern;
    eoc_text replacement;
    uint32_t flags;
    uint32_t scope;
    eoc_target target;
    uint64_t start;
    uint64_t end;
} eoc_find_options;

/*
 * Copied content. clip names it for the document it was copied in or given to, until the next copy there. left_out counts
 * what the format it came in had and a clip cannot hold, lost_changes the tracked changes that no paste brings along.
 * confidential is 1 when the source is encrypted: keep it out of clipboard histories and other devices. Since 1.1.
 */
typedef struct eoc_worker_clip {
    uint32_t size;
    uint32_t version;
    uint64_t clip;
    uint64_t pictures;
    uint64_t left_out;
    uint32_t lost_changes;
    uint32_t confidential;
} eoc_worker_clip;

/* data is released by the caller. start and end are the bytes of HTML that hold the content itself, else 0. Since 1.1. */
typedef struct eoc_clip_part {
    uint32_t size;
    uint32_t version;
    eoc_buffer data;
    uint64_t start;
    uint64_t end;
    uint64_t left_out;
} eoc_clip_part;

/*
 * Content from the system clipboard as EOC_CLIP_HTML, EOC_CLIP_RTF or EOC_CLIP_PACKAGE. The other fields are for HTML,
 * and zero for the rest: start and end are its fragment or 0, locale a tag such as de-DE tells how numbers and dates are
 * written, and year is used for dates without one. Since 1.1.
 */
typedef struct eoc_clip_source {
    uint32_t size;
    uint32_t version;
    uint32_t format;
    int32_t year;
    const uint8_t *data;
    uint64_t length;
    uint64_t start;
    uint64_t end;
    const char *locale;
    uint64_t locale_length;
} eoc_clip_source;

/*
 * left_out counts pictures, conditional formats and validations that this document cannot keep, changed_rules those that
 * changed, lost_changes the tracked changes that did not come along. Since 1.1.
 */
typedef struct eoc_worker_pasted {
    uint32_t size;
    uint32_t version;
    eoc_revision revision;
    uint64_t left_out;
    uint64_t changed_rules;
    uint32_t lost_changes;
    uint32_t reserved;
} eoc_worker_pasted;

/*
 * Quotas in bytes. 0 means no limit, except for reserved_memory, which is kept for saves and recovery, and
 * retained_scratch, which a running task keeps for reuse. Reaching high starts freeing memory and falling below low
 * ends it. Both are lowered to what the memory quota leaves. reclaim_ms is the time after which no further step to free
 * memory begins, recovery_ms the shortest time between two steps back. Since 1.1.
 */
typedef struct eoc_quotas {
    uint32_t size;
    uint32_t version;
    uint64_t memory;
    uint64_t document_memory;
    uint64_t task_memory;
    uint64_t temporary_disk;
    uint64_t high;
    uint64_t low;
    uint64_t reserved_memory;
    uint64_t retained_scratch;
    uint32_t reclaim_ms;
    uint32_t recovery_ms;
} eoc_quotas;

/* Bytes count the data itself, without the overhead of the allocator. Since 1.1. */
typedef struct eoc_engine_usage {
    uint32_t size;
    uint32_t version;
    uint64_t memory;
    uint64_t peak_memory;
    uint64_t temporary_disk;
    uint32_t running_tasks;
    uint32_t queued_tasks;
    uint32_t pressure; /* EOC_PRESSURE_*. */
    uint32_t reserved;
} eoc_engine_usage;

/* held_bytes includes a result until its buffer is released. Since 1.1. */
typedef struct eoc_task_usage {
    uint32_t size;
    uint32_t version;
    uint64_t held_bytes;
    uint64_t peak_bytes;
    uint32_t cancel_requested;
    uint32_t reserved;
} eoc_task_usage;

/* ---- Library ---- */

/* Return the interface version of the library: major << 16 | minor. Never fails. */
EOC_API uint32_t EOC_CALL eoc_abi_version(void);
/* Describe the library. Compatible with a header of the same major and the same or a lower minor. */
EOC_API eoc_status EOC_CALL eoc_version(eoc_version_info *info);
/* Copy the last failure of a call on this thread. status is EOC_OK when there was none. Leaves the record as it is. */
EOC_API eoc_status EOC_CALL eoc_last_error(eoc_error *error);

/* ---- Engine: closed by eoc_engine_close ---- */

/* Start an engine and its threads. Pass EOC_ABI_VERSION. options may be null. EOC_VERSION_MISMATCH reports both versions. */
EOC_API eoc_status EOC_CALL eoc_engine_create(uint32_t abi_version, const eoc_engine_options *options, eoc_engine *engine);
/* Read limits and usage. Works until eoc_engine_close succeeds. */
EOC_API eoc_status EOC_CALL eoc_engine_info_get(eoc_engine engine, eoc_engine_info *info);
/*
 * Begin closing without waiting, from any thread or callback. Cancels tasks and releases the handles made
 * from the engine except buffers. Events of finished work are still delivered, then each release function
 * runs. The engine handle stays valid for eoc_engine_info_get and eoc_engine_close. Repeating it has no effect.
 */
EOC_API eoc_status EOC_CALL eoc_engine_request_close(eoc_engine engine);
/*
 * Close the engine and release its handle. Waits for running work and callbacks. No callback runs after it
 * returns EOC_OK. Inside a callback it only does what eoc_engine_request_close does and returns
 * EOC_PENDING: call it again from outside. Of two overlapping calls one returns EOC_INVALID_HANDLE.
 */
EOC_API eoc_status EOC_CALL eoc_engine_close(eoc_engine engine);
/* Subscribe to events. On failure the release function does not run. Callbacks may start before this returns. */
EOC_API eoc_status EOC_CALL eoc_engine_subscribe(eoc_engine engine, const eoc_subscription_options *options, eoc_subscription *subscription);
/*
 * End a subscription. Outside a callback it waits for a running callback of this subscription, and on
 * return the release function has run. Inside a callback it returns at once: no further event arrives, and
 * the release function runs after a callback of this subscription that is still running.
 */
EOC_API eoc_status EOC_CALL eoc_unsubscribe(eoc_subscription subscription);

/* Read the quotas of an engine. A new engine has no limits. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_engine_quotas_get(eoc_engine engine, eoc_quotas *quotas);
/*
 * Replace all quotas. Read them first to change one. Work that is refused fails with memory.limit and changes nothing.
 * They hold for what lives in this process. A worker process has limits of its own. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_engine_quotas_set(eoc_engine engine, const eoc_quotas *quotas);
/* Read what the documents, tasks and results of an engine hold in this process. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_engine_usage_get(eoc_engine engine, eoc_engine_usage *usage);
/* Read the bytes of one EOC_MEMORY_* category. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_engine_category_usage(eoc_engine engine, uint32_t category, uint64_t *bytes);
/* Report memory pressure of the system, or its end with active 0. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_engine_memory_pressure(eoc_engine engine, uint32_t active);

/* ---- Buffer: released by eoc_buffer_release, independent of the engine ---- */

/* Lend the bytes of a buffer until eoc_buffer_release. They never change. */
EOC_API eoc_status EOC_CALL eoc_buffer_data(eoc_buffer buffer, eoc_bytes *bytes);
/* Release a buffer and end the loan of its bytes. */
EOC_API eoc_status EOC_CALL eoc_buffer_release(eoc_buffer buffer);

/* ---- Document: released by eoc_document_close ---- */

/* Identify a file by content. extension may be empty and is only compared. */
EOC_API eoc_status EOC_CALL eoc_probe(const uint8_t *data, uint64_t length, const char *extension, uint64_t extension_length, eoc_probe_info *info);
/* Create an empty document of a format EOC_FORMAT_DOCX to EOC_FORMAT_ODP. */
EOC_API eoc_status EOC_CALL eoc_document_create(eoc_engine engine, uint32_t format, uint32_t variant, eoc_document *document);
/* Open a document on this thread. data may be freed when it returns. */
EOC_API eoc_status EOC_CALL eoc_document_open(eoc_engine engine, const eoc_open_options *options, eoc_document *document);
/*
 * Open a document on a task thread. The bytes, credential and file handle are copied before this returns.
 * Workbooks without a credential report progress and stop at checkpoints. Other files are cancelled only
 * before they start or before the document is handed over.
 */
EOC_API eoc_status EOC_CALL eoc_document_open_async(eoc_engine engine, const eoc_open_options *options, eoc_task *task);
/* Read type, permissions and the current revision. */
EOC_API eoc_status EOC_CALL eoc_document_info_get(eoc_document document, eoc_document_info *info);
/*
 * Apply count edits as one undoable step, or none of them. The size of the first edit is the distance
 * between them. objects may be null, else it receives the inserted or changed object of each edit. The
 * error names the first edit that failed.
 */
EOC_API eoc_status EOC_CALL eoc_document_edit(eoc_document document, const eoc_revision *expected, const eoc_edit *edits, uint64_t count, uint64_t *objects, eoc_revision *result);
/*
 * Apply count operations as one undoable step, or none of them. See eoc_operation. The size of the first one is the
 * distance between them. Everything they point to may be freed when it returns. The error names the first operation
 * that failed as edit_index. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_document_apply(eoc_document document, const eoc_revision *expected, const eoc_operation *operations, uint64_t count, eoc_revision *result);
/*
 * List numbers of one EOC_ITEMS_*. count receives how many there are, and ids the first capacity of them. ids may be
 * null when capacity is 0. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_document_items(eoc_document document, const eoc_revision *expected, uint32_t kind, uint64_t *ids, uint64_t capacity, uint64_t *count);
/*
 * Read the source of a pivot table again, as one undoable step. report is any of its cells. All reports on the same
 * records are refreshed together. Fields whose columns are gone or have another heading leave the reports, with their
 * slicers and timelines, and nobody is asked. names receives a buffer with the names of those fields in UTF-8, each
 * followed by a zero byte, so that the caller can tell its user. more counts names that did not fit, which only
 * happens in a worker. EOC_CONFLICT when a report would be left without rows or values. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_document_refresh_pivot(eoc_document document, const eoc_revision *expected, const eoc_target *report, eoc_revision *result, eoc_buffer *names, uint64_t *more);
/* Undo one step. */
EOC_API eoc_status EOC_CALL eoc_document_undo(eoc_document document, const eoc_revision *expected, eoc_revision *result);
/* Redo one step. */
EOC_API eoc_status EOC_CALL eoc_document_redo(eoc_document document, const eoc_revision *expected, eoc_revision *result);
/*
 * Add a font file to the document fonts for frames. data is copied. Frames made earlier become stale. Waits for a
 * running recalculation or save. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_document_add_font(eoc_document document, const uint8_t *data, uint64_t length);
/*
 * Set one of EOC_CHART_WORD_* as UTF-8 text in the language of the user. Each is empty at first, and charts then show
 * nothing in its place. Frames made earlier become stale. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_document_set_chart_word(eoc_document document, uint32_t word, const char *text, uint64_t length);
/* Recalculate a workbook on a task thread. The edit is published only if expected is still current. */
EOC_API eoc_status EOC_CALL eoc_document_recalculate_async(eoc_document document, const eoc_recalculate_options *options, eoc_task *task);
/* Encode a snapshot of this document. buffer is 0 when EOC_SAVE_ORIGINAL needs no write. Writes no file. */
EOC_API eoc_status EOC_CALL eoc_document_save(eoc_document document, eoc_snapshot snapshot, uint32_t target, eoc_buffer *buffer);
/* Encode on a task thread. The task keeps the snapshot. Workbooks report progress and stop at checkpoints. */
EOC_API eoc_status EOC_CALL eoc_document_save_async(eoc_document document, eoc_snapshot snapshot, uint32_t target, eoc_task *task);
/* Record that the caller has durably written this snapshot. */
EOC_API eoc_status EOC_CALL eoc_document_mark_saved(eoc_document document, eoc_snapshot snapshot);
/*
 * Release a document and its views, and cancel its tasks, without waiting. Snapshots and frames stay
 * usable. EOC_EVENT_DOCUMENT_CLOSED tells when the last task let go of its memory and file handle.
 */
EOC_API eoc_status EOC_CALL eoc_document_close(eoc_document document);

/* Search on a task thread. The task gives an eoc_matches handle. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_document_find_async(eoc_document document, const eoc_find_options *options, eoc_task *task);
/* Replace every match as one undo step on a task thread, or none when it is cancelled. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_document_replace_async(eoc_document document, const eoc_find_options *options, eoc_task *task);
/* Read match number index in search order. count receives how many there are, also when index is past the end. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_matches_get(eoc_matches matches, uint64_t index, eoc_selection *selection, uint64_t *count);
/* Release the matches of a search. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_matches_release(eoc_matches matches);

/* ---- Snapshot: released by eoc_snapshot_release ---- */

/* Take the current state. It never changes. */
EOC_API eoc_status EOC_CALL eoc_document_snapshot(eoc_document document, eoc_snapshot *snapshot);
/* Read the revision and the number of objects. */
EOC_API eoc_status EOC_CALL eoc_snapshot_info_get(eoc_snapshot snapshot, eoc_snapshot_info *info);
/* Describe the object at a position in document order. */
EOC_API eoc_status EOC_CALL eoc_snapshot_object(eoc_snapshot snapshot, uint64_t index, eoc_object_info *info);
/* Lend the text of a paragraph, text box or cell until the snapshot is released. A formula reads as its source. */
/* Cells of Word documents hold paragraphs of their own. They cannot be listed or read here yet and give EOC_INVALID_ARGUMENT. */
EOC_API eoc_status EOC_CALL eoc_snapshot_text(eoc_snapshot snapshot, const eoc_target *target, eoc_text *text);
/* Read the value of a cell. */
EOC_API eoc_status EOC_CALL eoc_snapshot_cell(eoc_snapshot snapshot, const eoc_target *target, eoc_cell_result *result);
/* Release a snapshot and end the loan of its text. */
EOC_API eoc_status EOC_CALL eoc_snapshot_release(eoc_snapshot snapshot);

/* ---- Task: released by eoc_task_release ---- */

/* Read state, progress and times. */
EOC_API eoc_status EOC_CALL eoc_task_info_get(eoc_task task, eoc_task_info *info);
/* Read the memory of a task. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_task_usage_get(eoc_task task, eoc_task_usage *usage);
/* Copy why a finished task failed. status is EOC_OK when it succeeded. EOC_PENDING before it finishes. */
EOC_API eoc_status EOC_CALL eoc_task_error(eoc_task task, eoc_error *error);
/* Ask a task to stop, without waiting. A task that already published its result keeps it. */
EOC_API eoc_status EOC_CALL eoc_task_cancel(eoc_task task);
/* Wait until a task finishes. EOC_PENDING when milliseconds pass first. EOC_OK does not mean the task succeeded. */
EOC_API eoc_status EOC_CALL eoc_task_wait(eoc_task task, uint32_t milliseconds);
/*
 * Take the document, buffer or matches of a finished task, once. The caller releases it. EOC_PENDING before it finishes. For
 * EOC_RESULT_WORKER_DOCUMENT it is the number for the functions of that worker.
 */
EOC_API eoc_status EOC_CALL eoc_task_take(eoc_task task, eoc_handle *result);
/* Cancel a task if it still runs and release its handle, without waiting. A result not taken is released. */
EOC_API eoc_status EOC_CALL eoc_task_release(eoc_task task);

/* ---- View: released by eoc_view_release ---- */

/* Attach a view with its own selection. The content size is in EMUs. */
EOC_API eoc_status EOC_CALL eoc_view_attach(eoc_document document, uint64_t content_width, uint64_t content_height, eoc_view *view);
/* Select an object or cell. mode is EOC_SELECT_*. */
EOC_API eoc_status EOC_CALL eoc_view_select(eoc_view view, const eoc_revision *expected, const eoc_target *target, uint32_t mode);
/* Place the caret at a byte offset, or extend or add a text selection. */
EOC_API eoc_status EOC_CALL eoc_view_select_text(eoc_view view, const eoc_revision *expected, const eoc_target *target, uint64_t offset, uint32_t mode);
/* Read text selection number index. count receives how many there are, also when index is past the end. */
EOC_API eoc_status EOC_CALL eoc_view_selection(eoc_view view, uint64_t index, eoc_selection *selection, uint64_t *count);
/* Type text at every caret. Continuous typing in a view is one undo step. */
EOC_API eoc_status EOC_CALL eoc_view_type_text(eoc_view view, const eoc_revision *expected, const char *text, uint64_t length, eoc_revision *result);
/* Delete the selections, or one character next to every caret. direction is EOC_DELETE_*. */
EOC_API eoc_status EOC_CALL eoc_view_delete_text(eoc_view view, const eoc_revision *expected, uint32_t direction, eoc_revision *result);
/* Tell a view whether it has the keyboard focus. Losing it ends a composition. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_set_focus(eoc_view view, uint32_t focused);
/* Read focus, sizes of the selection and the active composition. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_info_get(eoc_view view, eoc_view_info *info);
/* Read whether EOC_ACTION_* can run now as EOC_ACTION_AVAILABLE and so on, and why not as EOC_REASON_*. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_action(eoc_view view, const eoc_revision *expected, uint32_t action, uint32_t *state, uint32_t *reason);
/* Move the caret, or the end of the selection with extend 1. movement is EOC_MOVE_*. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_move_caret(eoc_view view, const eoc_revision *expected, uint32_t movement, uint32_t extend);
/* Copy the text of selection number index. The library never touches the system clipboard. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_copy_text(eoc_view view, const eoc_revision *expected, uint64_t index, eoc_buffer *text);
/* Replace the selections as one undo step, with one text for all of them or one for each. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_paste_text(eoc_view view, const eoc_revision *expected, const eoc_text *texts, uint64_t count, eoc_revision *result);
/*
 * Start composing text with an input method at the caret or selection of a focused view. The document does not change
 * before the commit. A lost focus, a new selection and an edit end the composition. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_view_begin_composition(eoc_view view, const eoc_revision *expected, uint64_t *composition);
/* Replace the text being composed. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_update_composition(eoc_view view, uint64_t composition, const char *text, uint64_t length);
/* Find where the composed text starts, to place the candidate window. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_composition_anchor(eoc_view view, uint64_t composition, eoc_target *target, uint64_t *offset);
/* Write the final text as one undo step and end the composition. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_commit_composition(eoc_view view, uint64_t composition, const char *text, uint64_t length, eoc_revision *result);
/* End the composition and write nothing. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_view_cancel_composition(eoc_view view, uint64_t composition);
/* Release a view. */
EOC_API eoc_status EOC_CALL eoc_view_release(eoc_view view);

/* ---- Frame: released by eoc_frame_release ---- */

/* Lay out the current revision for a viewport. The size of the first draw is the distance between them. */
EOC_API eoc_status EOC_CALL eoc_view_frame(eoc_view view, const eoc_viewport *viewport, const eoc_draw *draws, uint64_t count, eoc_frame *frame);
/* Find what a device position shows. EOC_STALE_REVISION when frame is not the latest of this view. */
EOC_API eoc_status EOC_CALL eoc_view_hit(eoc_view view, eoc_frame frame, double x, double y, eoc_hit *hit);
/* Paint an area. pixels receives a buffer of stride * height bytes. */
EOC_API eoc_status EOC_CALL eoc_frame_paint(eoc_frame frame, const eoc_rect *area, eoc_buffer *pixels, eoc_tile *tile);
/* Release a frame. */
EOC_API eoc_status EOC_CALL eoc_frame_release(eoc_frame frame);

/* ---- Worker process: closed by eoc_worker_close ---- */

/*
 * Start the eoc-worker program of the same build and take ownership of the process. The numbers of its documents
 * are only valid with that worker. directory is a private local folder that is kept across restarts: recovery
 * points of changed documents are written there about every 10 seconds. When the process ends, each document it
 * held gives one EOC_EVENT_WORKER_EXITED within a second or at the next call.
 */
EOC_API eoc_status EOC_CALL eoc_worker_start(eoc_engine engine, const eoc_worker_options *options, eoc_worker *worker);
/* Read the process. running is 0 after it ended. */
EOC_API eoc_status EOC_CALL eoc_worker_info_get(eoc_worker worker, eoc_worker_info *info);
/* Create an empty document of the worker's application. Starts a new process when the previous one ended. */
EOC_API eoc_status EOC_CALL eoc_worker_open(eoc_worker worker, uint64_t *document);
/*
 * Run EOC_WORKER_*. text is the paragraph to add at the end and empty otherwise. EOC_COMMIT_UNKNOWN when the
 * process ended before it confirmed an edit. Nothing is repeated.
 */
EOC_API eoc_status EOC_CALL eoc_worker_execute(eoc_worker worker, uint64_t document, uint64_t expected, uint32_t command, const char *text, uint64_t length, eoc_worker_state *state);
/* Write a recovery point of a document now. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_write_point(eoc_worker worker, uint64_t document);
/*
 * Reopen the next affected document from its newest recovery point, or from its file or bytes when they are newer.
 * document is 0 when none is left. state has the revision to go on from. Changes made after that content are lost.
 * eoc_worker_document_info_get tells where it came from. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_recover(eoc_worker worker, eoc_worker_state *state);
/*
 * Open a file. The library keeps the path and saves there. A file that is open already gives the number of that
 * document. EOC_PASSWORD_REQUIRED and EOC_INVALID_PASSWORD ask for a credential, which is copied. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_open_file(eoc_worker worker, const eoc_worker_file_options *options, uint64_t *document);
/* Read the state of a document and its file. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_document_info_get(eoc_worker worker, uint64_t document, eoc_worker_document_info *info);
/*
 * Save to the document's own file and wait for the disk. Nothing is written when the file is current.
 * EOC_CONFLICT when another program changed the file, EOC_READ_ONLY when the document has none, and
 * EOC_COMMIT_UNKNOWN when nobody can tell whether the file was replaced: ask eoc_worker_settle then. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_save(eoc_worker worker, uint64_t document, eoc_worker_document_info *info);
/*
 * Save to another path in the same format and keep saving there. An existing file is EOC_CONFLICT unless replace
 * is 1. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_save_as(eoc_worker worker, uint64_t document, const char *path, uint64_t length, uint32_t replace, eoc_worker_document_info *info);
/* Save automatically this long after a change, or never with 0. The document needs a file. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_set_autosave(eoc_worker worker, uint64_t document, uint64_t milliseconds);
/*
 * Find out how a save ended that returned EOC_COMMIT_UNKNOWN, as EOC_SAVE_*. Nothing is written.
 * EOC_SAVE_NOT_COMMITTED also when no such save is open. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_settle(eoc_worker worker, uint64_t document, uint32_t *result);
/*
 * Take over the next document that an earlier process with the same directory and application lost. Call it after
 * eoc_worker_start until branch is zero. The first call reads the directory. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_recover_lost(eoc_worker worker, eoc_worker_lost *lost);
/*
 * Take over one of them with its credential, after EOC_PASSWORD_REQUIRED. document is 0 when everything was in its
 * file. One that is taken over already gives the number of that document. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_recover_branch(eoc_worker worker, const uint64_t *branch, const uint8_t *credential, uint64_t credential_length, uint64_t *document);
/* Create an empty document of a format of the worker's application, as eoc_document_create does. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_create(eoc_worker worker, uint32_t format, uint32_t variant, uint64_t *document);
/*
 * Open bytes that belong to no file. Both ranges are copied. eoc_worker_save_as gives the document a file, or
 * eoc_worker_encode its bytes. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_open_bytes(eoc_worker worker, const uint8_t *data, uint64_t length, const uint8_t *credential, uint64_t credential_length, uint64_t *document);
/*
 * The functions below name the revision they start from, as eoc_document_edit does. A worker keeps only the current
 * one: EOC_STALE_REVISION after a later change.
 */
/* Apply count edits as one undoable step, or none of them. See eoc_document_edit. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_edit(eoc_worker worker, uint64_t document, const eoc_revision *expected, const eoc_edit *edits, uint64_t count, uint64_t *objects, eoc_revision *result);
/* Apply count operations as one undoable step, or none of them. See eoc_document_apply. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_apply(eoc_worker worker, uint64_t document, const eoc_revision *expected, const eoc_operation *operations, uint64_t count, eoc_revision *result);
/* List numbers of one EOC_ITEMS_*. See eoc_document_items. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_items(eoc_worker worker, uint64_t document, const eoc_revision *expected, uint32_t kind, uint64_t *ids, uint64_t capacity, uint64_t *count);
/* Read the source of a pivot table again. See eoc_document_refresh_pivot. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_refresh_pivot(eoc_worker worker, uint64_t document, const eoc_revision *expected, const eoc_target *report, eoc_revision *result, eoc_buffer *names, uint64_t *more);
/* Describe the object at a position in document order. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_object(eoc_worker worker, uint64_t document, const eoc_revision *expected, uint64_t index, eoc_object_info *info);
/* Copy the text of a paragraph, text box or cell into a buffer. A formula reads as its source. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_text(eoc_worker worker, uint64_t document, const eoc_revision *expected, const eoc_target *target, eoc_buffer *buffer);
/* Read the value of a cell. Its text belongs to buffer, which the caller releases. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_cell(eoc_worker worker, uint64_t document, const eoc_revision *expected, const eoc_target *target, eoc_cell_result *result, eoc_buffer *buffer);
/*
 * Add a font file for the views of a document. data is copied. Give it again after eoc_worker_recover. The library
 * uses no fonts of the system by itself. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_add_font(eoc_worker worker, uint64_t document, const uint8_t *data, uint64_t length);
/* Set one of EOC_CHART_WORD_*. Give it again after eoc_worker_recover. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_set_chart_word(eoc_worker worker, uint64_t document, uint32_t word, const char *text, uint64_t length);
/*
 * Recalculate a workbook. cell_limit and parallelism must be 0, as the worker has limits of its own. Other calls for
 * this worker wait until the task finishes. A cancelled task changes nothing. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_recalculate_async(eoc_worker worker, uint64_t document, const eoc_recalculate_options *options, eoc_task *task);
/*
 * The functions with _async do on a task thread what those without do, and copy their input before they return. Other
 * calls for the worker wait until the task finishes. It can be cancelled only until its turn comes.
 */
/* eoc_worker_open_file as a task. A document that nobody takes is closed. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_open_file_async(eoc_worker worker, const eoc_worker_file_options *options, eoc_task *task);
/* eoc_worker_open_bytes as a task. A document that nobody takes is closed. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_open_bytes_async(eoc_worker worker, const uint8_t *data, uint64_t length, const uint8_t *credential, uint64_t credential_length, eoc_task *task);
/* eoc_worker_save as a task. It tells the saved revision. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_save_async(eoc_worker worker, uint64_t document, eoc_task *task);
/* eoc_worker_save_as as a task. It tells the saved revision. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_save_as_async(eoc_worker worker, uint64_t document, const char *path, uint64_t length, uint32_t replace, eoc_task *task);
/* eoc_worker_encode as a task, whose result is a buffer. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_encode_async(eoc_worker worker, uint64_t document, const eoc_revision *expected, eoc_task *task);
/* Encode the document in its own format. Writes no file. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_encode(eoc_worker worker, uint64_t document, const eoc_revision *expected, eoc_buffer *buffer);
/*
 * Record that the caller has durably written the bytes of the last eoc_worker_encode, which had this revision.
 * Older recovery points are given up, and the library keeps the bytes to reopen the document after a loss.
 * EOC_INVALID_ARGUMENT when the document has a file, which eoc_worker_save writes. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_mark_saved(eoc_worker worker, uint64_t document, const eoc_revision *saved);

/*
 * Attach a view with its own selection. Its number is only valid with this document, and only until
 * eoc_worker_view_release, the end of the document or the end of the process. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_view_attach(eoc_worker worker, uint64_t document, uint64_t content_width, uint64_t content_height, uint64_t *view);
/* Set the window of a view in device pixels. max_tile_bytes of the engine bounds its picture. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_set_viewport(eoc_worker worker, uint64_t document, uint64_t view, const eoc_viewport *viewport);
/*
 * Show sheet or slide number index. count receives how many there are, also when index is past the end.
 * EOC_UNSUPPORTED for text documents, whose pages follow each other in one view. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_view_show(eoc_worker worker, uint64_t document, uint64_t view, uint64_t index, uint64_t *count);
/* Select an object or cell. mode is EOC_SELECT_*. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_select(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, const eoc_target *target, uint32_t mode);
/* Place the caret at a byte offset, or extend or add a text selection. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_select_text(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, const eoc_target *target, uint64_t offset, uint32_t mode);
/* Read text selection number index. count receives how many there are, also when index is past the end. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_selection(eoc_worker worker, uint64_t document, uint64_t view, uint64_t index, eoc_selection *selection, uint64_t *count);
/* Type text at every caret. Continuous typing in a view is one undo step. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_type_text(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, const char *text, uint64_t length, eoc_revision *result);
/* Delete the selections, or one character next to every caret. direction is EOC_DELETE_*. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_delete_text(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint32_t direction, eoc_revision *result);
/*
 * Draw the whole window of a view: pages, sheet or slide, without carets and selections, whose places
 * eoc_worker_view_marks tells. pixels receives a buffer of stride * height bytes. Only what changed since the last picture of this view is drawn anew. EOC_UNSUPPORTED when
 * no font was added for the text. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_view_paint(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, eoc_buffer *pixels, eoc_tile *tile);
/* Find the text, cell or object at a position in the window. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_hit(eoc_worker worker, uint64_t document, uint64_t view, double x, double y, eoc_worker_hit *hit);
/*
 * Find the carets and selections inside the window, carets first. count receives how many there are, and marks the first
 * capacity of them. It may be null when capacity is 0. The size of the first mark is the distance between them. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_view_marks(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, eoc_worker_mark *marks, uint64_t capacity, uint64_t *count);
/* See eoc_view_set_focus. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_set_focus(eoc_worker worker, uint64_t document, uint64_t view, uint32_t focused);
/* See eoc_view_info_get. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_info_get(eoc_worker worker, uint64_t document, uint64_t view, eoc_view_info *info);
/* See eoc_view_action. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_action(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint32_t action, uint32_t *state, uint32_t *reason);
/* See eoc_view_move_caret. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_move_caret(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint32_t movement, uint32_t extend);
/* See eoc_view_copy_text. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_copy_text(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint64_t index, eoc_buffer *text);
/* See eoc_view_paste_text. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_paste_text(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, const eoc_text *texts, uint64_t count, eoc_revision *result);
/* See eoc_view_begin_composition. The picture of the view shows the composed text. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_begin_composition(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint64_t *composition);
/* See eoc_view_update_composition. caret is the input method's caret in bytes of text. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_update_composition(eoc_worker worker, uint64_t document, uint64_t view, uint64_t composition, const char *text, uint64_t length, uint64_t caret);
/* See eoc_view_composition_anchor. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_composition_anchor(eoc_worker worker, uint64_t document, uint64_t view, uint64_t composition, eoc_target *target, uint64_t *offset);
/* See eoc_view_commit_composition. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_commit_composition(eoc_worker worker, uint64_t document, uint64_t view, uint64_t composition, const char *text, uint64_t length, eoc_revision *result);
/* See eoc_view_cancel_composition. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_cancel_composition(eoc_worker worker, uint64_t document, uint64_t view, uint64_t composition);
/* See eoc_document_find_async. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_find_async(eoc_worker worker, uint64_t document, const eoc_find_options *options, eoc_task *task);
/* See eoc_document_replace_async. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_replace_async(eoc_worker worker, uint64_t document, const eoc_find_options *options, eoc_task *task);

/*
 * Copy the selection of a view with its formats. With cut 1 the content stays until eoc_worker_finish_cut: put it on the
 * system clipboard first. To paste into another document, give that one the EOC_CLIP_PACKAGE of the clip. Since 1.1.
 */
EOC_API eoc_status EOC_CALL eoc_worker_view_copy(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint32_t cut, eoc_worker_clip *clip);
/* Remove the cut content as one undo step. expected is the revision it was cut from: a later change keeps it. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_finish_cut(eoc_worker worker, uint64_t document, uint64_t clip, const eoc_revision *expected, eoc_revision *result);
/* End a cut that the system clipboard did not take. Nothing is removed. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_abandon_cut(eoc_worker worker, uint64_t document, uint64_t clip);
/* Read a clip as EOC_CLIP_*. index is the number of a picture, whose bytes are those of its file, and else 0. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_clip_get(eoc_worker worker, uint64_t document, uint64_t clip, uint32_t format, uint64_t index, eoc_clip_part *part);
/* Give a document content from the system clipboard. clip is 0 when it shows nothing. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_hold_clip(eoc_worker worker, uint64_t document, const eoc_clip_source *source, eoc_worker_clip *clip);
/* Paste a clip of this document at the selection of a view as one undo step. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_paste_clip(eoc_worker worker, uint64_t document, uint64_t view, const eoc_revision *expected, uint64_t clip, eoc_worker_pasted *pasted);
/* Release a view. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_view_release(eoc_worker worker, uint64_t document, uint64_t view);

/* Close a document and give up its changes and recovery points, as its user decided. Since 1.1. */
EOC_API eoc_status EOC_CALL eoc_worker_discard_document(eoc_worker worker, uint64_t document);
/* Close a document in the worker. EOC_UNSAVED when it has changes, and then it stays open. */
EOC_API eoc_status EOC_CALL eoc_worker_close_document(eoc_worker worker, uint64_t document);
/*
 * End the process and release the handle, also when it reports that the process did not end cleanly. Changes that
 * are not saved go into recovery points first, for eoc_worker_recover_lost of the next worker.
 * Inside a callback it does not wait and returns EOC_OK.
 */
EOC_API eoc_status EOC_CALL eoc_worker_close(eoc_worker worker);

#ifdef __cplusplus
}

namespace eoc {
/* Turns an exception thrown by F into EOC_INTERNAL_ERROR, which ends the subscription. */
template <eoc_status (*F)(void *, const eoc_event *)>
eoc_status EOC_CALL guarded(void *context, const eoc_event *event) EOC_NOEXCEPT {
    try {
        return F(context, event);
    } catch (...) {
        return EOC_INTERNAL_ERROR;
    }
}
} /* namespace eoc */
#endif

#endif
