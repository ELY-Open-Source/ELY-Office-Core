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
    EOC_FEATURE_WORKERS = 16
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

enum { EOC_TASK_OPEN = 1, EOC_TASK_SAVE = 2, EOC_TASK_RECALCULATE = 3 };

enum { EOC_TASK_QUEUED = 1, EOC_TASK_RUNNING = 2, EOC_TASK_FINISHED = 3 };

enum {
    EOC_RESULT_NONE = 0,
    EOC_RESULT_DOCUMENT = 1,
    EOC_RESULT_BUFFER = 2,
    EOC_RESULT_UNCHANGED = 3,
    EOC_RESULT_REVISION = 4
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

enum { EOC_HIT_NONE = 0, EOC_HIT_OBJECT = 1, EOC_HIT_OVERLAY = 2 };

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
    EOC_RECOVERED_POINT = 2 /* Read from a recovery point, as a copy without a file. */
};

/* What is known about a save whose result was unknown. Since 1.1. */
enum {
    EOC_SAVE_COMMITTED = 1,
    EOC_SAVE_NOT_COMMITTED = 2,
    EOC_SAVE_IN_PROGRESS = 3,
    EOC_SAVE_UNKNOWN = 4
};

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
 * subject is the task, document or worker the event is about. document is the document handle, or the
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
 * the style that follows its style. Workers also offer InsertParagraphAfter, operation 68, which does so
 * behind any paragraph. REPLACE_TEXT replaces the bytes start to end of target. SET_CELL writes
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
    uint64_t revision;
    uint64_t saved_revision;
    uint32_t modified;
    uint32_t read_only;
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
/* Copy why a finished task failed. status is EOC_OK when it succeeded. EOC_PENDING before it finishes. */
EOC_API eoc_status EOC_CALL eoc_task_error(eoc_task task, eoc_error *error);
/* Ask a task to stop, without waiting. A task that already published its result keeps it. */
EOC_API eoc_status EOC_CALL eoc_task_cancel(eoc_task task);
/* Wait until a task finishes. EOC_PENDING when milliseconds pass first. EOC_OK does not mean the task succeeded. */
EOC_API eoc_status EOC_CALL eoc_task_wait(eoc_task task, uint32_t milliseconds);
/* Take the document or buffer of a finished task, once. The caller releases it. EOC_PENDING before it finishes. */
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
 * Reopen the next affected document from its newest recovery point. document is 0 when none is left. state has the
 * revision to go on from. EOC_CORRUPT when the document has no point. Since 1.1.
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
