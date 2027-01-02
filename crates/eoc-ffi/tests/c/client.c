/* Drives the interface through its public header. Arguments: worker program, other library, encrypted file, scratch file, font. */
#include "support.h"

enum { CELLS = 1500 };

static eoc_engine engine_new(uint32_t threads) {
    eoc_engine_options options;
    eoc_engine engine = 0;
    INIT(options);
    options.task_threads = threads;
    OK(eoc_engine_create(EOC_ABI_VERSION, &options, &engine));
    CHECK(engine != 0);
    return engine;
}

static eoc_document document_new(eoc_engine engine, uint32_t format) {
    eoc_document document = 0;
    OK(eoc_document_create(engine, format, EOC_VARIANT_DEFAULT, &document));
    return document;
}

static void versions(void) {
    eoc_version_info info;
    eoc_engine engine = 77;
    eoc_error error;
    INIT(info);
    CHECK(eoc_abi_version() == EOC_ABI_VERSION);
    OK(eoc_version(&info));
    CHECK(info.abi_major == EOC_ABI_VERSION >> 16 && info.abi_minor == (EOC_ABI_VERSION & 0xffff));
    CHECK(info.product.length > 0 && info.size == sizeof(info));
    CHECK(info.features & EOC_FEATURE_DOCUMENTS);
    CHECK(eoc_engine_create(EOC_ABI_VERSION + 0x10000u, NULL, &engine) == EOC_VERSION_MISMATCH);
    error = last_error();
    CHECK(key_is(&error, "abi.version") && error.expected == EOC_ABI_VERSION);
    CHECK(error.actual == EOC_ABI_VERSION + 0x10000u && error.commit == EOC_COMMIT_NONE);
    CHECK(eoc_engine_create(EOC_ABI_VERSION + 1, NULL, &engine) == EOC_VERSION_MISMATCH);
    CHECK(eoc_engine_create(EOC_ABI_VERSION - 0x10000u, NULL, &engine) == EOC_VERSION_MISMATCH);
    CHECK(engine == 77);
}

/* A client built against a later header with more fields, and one built against an earlier header. */
static void sizes(void) {
    struct { eoc_version_info known; uint64_t later[2]; } newer;
    struct { eoc_engine_options known; uint64_t later; } options;
    union { eoc_version_info info; unsigned char bytes[sizeof(eoc_version_info)]; } older;
    union { eoc_version_info info; unsigned char bytes[sizeof(eoc_version_info) + 1]; uint64_t align; } odd;
    eoc_version_info info;
    eoc_engine engine = 0;
    eoc_error error;

    memset(&newer, 0xAB, sizeof(newer));
    newer.known.size = sizeof(newer);
    newer.known.version = EOC_STRUCT_VERSION;
    OK(eoc_version(&newer.known));
    CHECK(newer.known.size == sizeof(eoc_version_info) && newer.later[0] == 0 && newer.later[1] == 0);

    memset(&older, 0xAB, sizeof(older));
    older.info.size = offsetof(eoc_version_info, features);
    older.info.version = EOC_STRUCT_VERSION;
    OK(eoc_version(&older.info));
    CHECK(older.info.size == offsetof(eoc_version_info, features) && older.info.abi_major == 1);
    CHECK(older.bytes[offsetof(eoc_version_info, features)] == 0xAB);
    CHECK(older.bytes[sizeof(older) - 1] == 0xAB);

    memset(&options, 0, sizeof(options));
    options.known.size = sizeof(options);
    options.known.version = EOC_STRUCT_VERSION;
    OK(eoc_engine_create(EOC_ABI_VERSION, &options.known, &engine));
    OK(eoc_engine_close(engine));
    options.later = 1;
    CHECK(eoc_engine_create(EOC_ABI_VERSION, &options.known, &engine) == EOC_VERSION_MISMATCH);
    error = last_error();
    CHECK(key_is(&error, "abi.unknown_field"));

    INIT(info);
    info.size -= 16;
    CHECK(eoc_version(&info) == EOC_INVALID_ARGUMENT);
    INIT(info);
    info.size += 4;
    CHECK(eoc_version(&info) == EOC_INVALID_ARGUMENT);
    INIT(info);
    info.size = 0xfffffff8u;
    CHECK(eoc_version(&info) == EOC_INVALID_ARGUMENT);
    INIT(info);
    info.version = 2;
    CHECK(eoc_version(&info) == EOC_VERSION_MISMATCH);
    CHECK(eoc_version(NULL) == EOC_INVALID_ARGUMENT);
    memset(&odd, 0, sizeof(odd));
    CHECK(eoc_version((eoc_version_info *)(void *)(odd.bytes + 1)) == EOC_INVALID_ARGUMENT);
    error = last_error();
    CHECK(key_is(&error, "abi.unaligned_pointer"));
}

typedef eoc_status(EOC_CALL *create_fn)(uint32_t, const eoc_engine_options *, eoc_engine *);
typedef eoc_status(EOC_CALL *close_fn)(eoc_engine);

static void handles(const char *other) {
    eoc_engine engine = engine_new(1), foreign = 0;
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX), second;
    eoc_snapshot snapshot = 0;
    eoc_view view = 0;
    eoc_document_info info;
    eoc_error error;
    create_fn create = (create_fn)library_symbol(other, "eoc_engine_create");
    close_fn close_other = (close_fn)library_symbol(other, "eoc_engine_close");

    OK(eoc_document_snapshot(document, &snapshot));
    OK(eoc_view_attach(document, 1000000, 1000000, &view));
    INIT(info);
    CHECK(eoc_document_info_get(0, &info) == EOC_INVALID_HANDLE);
    CHECK(eoc_document_info_get(document + 1000000, &info) == EOC_INVALID_HANDLE);
    CHECK(eoc_document_info_get(snapshot, &info) == EOC_INVALID_HANDLE);
    CHECK(eoc_snapshot_release(document) == EOC_INVALID_HANDLE);
    CHECK(eoc_buffer_release(engine) == EOC_INVALID_HANDLE);
    CHECK(eoc_engine_close(document) == EOC_INVALID_HANDLE);
    error = last_error();
    CHECK(key_is(&error, "abi.handle"));

    CHECK(create != NULL && close_other != NULL && create != eoc_engine_create);
    OK(create(EOC_ABI_VERSION, NULL, &foreign));
    CHECK(eoc_document_create(foreign, EOC_FORMAT_DOCX, 0, &second) == EOC_INVALID_HANDLE);
    CHECK(eoc_engine_close(foreign) == EOC_INVALID_HANDLE);
    CHECK(close_other(engine) == EOC_INVALID_HANDLE);
    OK(close_other(foreign));

    OK(eoc_snapshot_release(snapshot));
    CHECK(eoc_snapshot_release(snapshot) == EOC_INVALID_HANDLE);
    OK(eoc_document_close(document));
    CHECK(eoc_document_close(document) == EOC_INVALID_HANDLE);
    CHECK(eoc_document_info_get(document, &info) == EOC_INVALID_HANDLE);
    CHECK(eoc_view_release(view) == EOC_INVALID_HANDLE);
    second = document_new(engine, EOC_FORMAT_DOCX);
    CHECK(second != document);
    CHECK(eoc_document_info_get(document, &info) == EOC_INVALID_HANDLE);
    OK(eoc_engine_close(engine));
    CHECK(eoc_engine_close(engine) == EOC_INVALID_HANDLE);
    CHECK(eoc_document_close(second) == EOC_INVALID_HANDLE);
}

static eoc_buffer save(eoc_document document, uint32_t target) {
    eoc_snapshot snapshot = 0;
    eoc_buffer buffer = 0;
    OK(eoc_document_snapshot(document, &snapshot));
    OK(eoc_document_save(document, snapshot, target, &buffer));
    OK(eoc_snapshot_release(snapshot));
    return buffer;
}

/* Edits, borrowed text, buffers that outlive the engine and inputs that are overwritten after the call. */
static void documents(void) {
    static const char SECOND[] = "\xE4\xB8\xAD\xE6\x96\x87 second";
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX), copy = 0;
    eoc_revision start = current(document), revision = start, stale;
    eoc_edit edits[3];
    uint64_t objects[3] = {0, 0, 0}, first;
    eoc_snapshot before = 0, after = 0;
    eoc_snapshot_info info;
    eoc_document_info state;
    eoc_object_info object;
    eoc_target target;
    eoc_text text, again;
    eoc_bytes bytes;
    eoc_buffer buffer;
    eoc_open_options options;
    eoc_task task = 0;
    eoc_task_info finished;
    eoc_probe_info probe;
    eoc_error error;
    uint8_t *input;
    uint64_t length;

    edits[0] = paragraph("first");
    edits[1] = paragraph(SECOND);
    edits[2] = paragraph("");
    OK(eoc_document_edit(document, &revision, edits, 3, objects, &revision));
    CHECK(revision.revision == start.revision + 1 && objects[0] != objects[1] && objects[2] != 0);
    first = objects[0];
    OK(eoc_document_snapshot(document, &before));
    target = object_target(first);
    OK(eoc_snapshot_text(before, &target, &text));
    CHECK(text_is(text, "first"));

    /* The second edit fails, so the first must not be visible either. */
    INIT(edits[0]);
    edits[0].kind = EOC_EDIT_REPLACE_TEXT;
    edits[0].target = target;
    edits[0].end = 5;
    edits[0].text = "changed";
    edits[0].text_length = 7;
    edits[1] = edits[0];
    edits[1].target.object = object_target(objects[1]).object;
    edits[1].end = 1;
    stale = revision;
    CHECK(eoc_document_edit(document, &revision, edits, 2, NULL, &revision) == EOC_INVALID_ARGUMENT);
    error = last_error();
    CHECK(error.edit_index == 1 && error.commit == EOC_COMMIT_NONE && same(revision, stale));
    CHECK(same(current(document), revision));
    edits[1].text = "\xFF";
    edits[1].text_length = 1;
    CHECK(eoc_document_edit(document, &revision, edits, 2, NULL, &revision) == EOC_INVALID_ARGUMENT);
    error = last_error();
    CHECK(key_is(&error, "abi.utf8") && error.edit_index == 1);

    OK(eoc_document_edit(document, &revision, edits, 1, NULL, &revision));
    CHECK(eoc_document_edit(document, &stale, edits, 1, NULL, &stale) == EOC_STALE_REVISION);
    error = last_error();
    CHECK(error.retryable && error.expected == stale.revision && error.actual == revision.revision);
    OK(eoc_document_snapshot(document, &after));
    OK(eoc_snapshot_text(after, &target, &again));
    CHECK(text_is(again, "changed") && text_is(text, "first"));
    OK(eoc_document_undo(document, &revision, &revision));
    OK(eoc_document_redo(document, &revision, &revision));
    CHECK(eoc_document_redo(document, &revision, &revision) == EOC_CONFLICT);

    INIT(info);
    OK(eoc_snapshot_info_get(before, &info));
    CHECK(info.object_count >= 3);
    INIT(object);
    OK(eoc_snapshot_object(before, info.object_count - 1, &object));
    CHECK(object.kind == EOC_OBJECT_PARAGRAPH && object.object == objects[2]);
    CHECK(eoc_snapshot_object(before, info.object_count, &object) == EOC_INVALID_ARGUMENT);

    buffer = save(document, EOC_SAVE_NEW_FILE);
    CHECK(eoc_document_save(document, after, EOC_SAVE_ORIGINAL, &buffer) == EOC_READ_ONLY);
    INIT(state);
    OK(eoc_document_info_get(document, &state));
    CHECK(state.modified && state.can_undo && !state.can_redo && state.app == EOC_APP_DOC);
    OK(eoc_document_mark_saved(document, after));
    OK(eoc_document_info_get(document, &state));
    CHECK(!state.modified && state.saved_revision > 0);
    OK(eoc_document_close(document));
    CHECK(text_is(text, "first") && text_is(again, "changed"));

    OK(eoc_buffer_data(buffer, &bytes));
    INIT(probe);
    OK(eoc_probe(bytes.data, bytes.length, "xlsx", 4, &probe));
    CHECK(probe.format == EOC_FORMAT_DOCX && probe.extension_conflict && probe.input == EOC_INPUT_DOCUMENT);
    length = bytes.length;
    input = (uint8_t *)malloc((size_t)length);
    CHECK(input != NULL);
    memcpy(input, bytes.data, (size_t)length);
    INIT(options);
    options.data = input;
    options.length = length;
    OK(eoc_document_open_async(engine, &options, &task));
    memset(input, 0xCD, (size_t)length);
    free(input);
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(finished);
    OK(eoc_task_info_get(task, &finished));
    CHECK(finished.state == EOC_TASK_FINISHED && finished.status == EOC_OK && finished.result == EOC_RESULT_DOCUMENT);
    OK(eoc_task_take(task, &copy));
    CHECK(eoc_task_take(task, &copy) == EOC_CONFLICT);
    OK(eoc_task_release(task));
    CHECK(eoc_task_release(task) == EOC_INVALID_HANDLE);
    OK(eoc_document_snapshot(copy, &after));
    INIT(object);
    OK(eoc_snapshot_object(after, info.object_count - 2, &object));
    target = object_target(object.object);
    OK(eoc_snapshot_text(after, &target, &text));
    CHECK(text_is(text, SECOND));

    options.data = (const uint8_t *)"PK\3\4 not a package";
    options.length = 19;
    CHECK(eoc_document_open(engine, &options, &copy) != EOC_OK);
    OK(eoc_document_open_async(engine, &options, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(error);
    OK(eoc_task_error(task, &error));
    CHECK(error.status != EOC_OK && error.key_length > 0);
    CHECK(eoc_task_take(task, &copy) == error.status);

    OK(eoc_engine_close(engine));
    OK(eoc_buffer_data(buffer, &bytes));
    CHECK(bytes.length == length && memcmp(bytes.data, "PK", 2) == 0);
    OK(eoc_buffer_release(buffer));
    CHECK(eoc_buffer_release(buffer) == EOC_INVALID_HANDLE);
}

static eoc_edit cell(uint64_t table, uint32_t row, uint32_t column, uint32_t kind, const char *text, double number) {
    eoc_edit edit;
    INIT(edit);
    edit.kind = EOC_EDIT_SET_CELL;
    edit.target.object = table;
    edit.target.kind = EOC_TARGET_CELL;
    edit.target.row = row;
    edit.target.column = column;
    edit.value_kind = kind;
    edit.text = text;
    edit.text_length = text ? strlen(text) : 0;
    edit.number = number;
    return edit;
}

static uint64_t first_table(eoc_document document) {
    eoc_snapshot snapshot = 0;
    eoc_object_info object;
    OK(eoc_document_snapshot(document, &snapshot));
    INIT(object);
    OK(eoc_snapshot_object(snapshot, 0, &object));
    CHECK(object.kind == EOC_OBJECT_TABLE && object.rows > 0 && object.columns > 0);
    OK(eoc_snapshot_release(snapshot));
    return object.object;
}

static eoc_cell_result read_cell(eoc_snapshot snapshot, uint64_t table, uint32_t column) {
    eoc_cell_result result;
    eoc_edit at = cell(table, 0, column, 0, NULL, 0);
    INIT(result);
    OK(eoc_snapshot_cell(snapshot, &at.target, &result));
    return result;
}

static void calculation(void) {
    eoc_engine engine = engine_new(2);
    eoc_document document = document_new(engine, EOC_FORMAT_XLSX), text = document_new(engine, EOC_FORMAT_DOCX);
    uint64_t table = first_table(document);
    eoc_revision revision = current(document);
    eoc_recalculate_options options;
    eoc_snapshot snapshot = 0;
    eoc_cell_result result;
    eoc_task task = 0;
    eoc_task_info info;
    eoc_error error;
    eoc_edit edits[4];

    edits[0] = cell(table, 0, 0, EOC_VALUE_NUMBER, NULL, 21);
    edits[1] = cell(table, 0, 1, EOC_VALUE_FORMULA, "=A1*2", 0);
    edits[2] = cell(table, 0, 2, EOC_VALUE_FORMULA, "=\"n\"&B1", 0);
    edits[3] = cell(table, 0, 3, EOC_VALUE_BOOLEAN, NULL, 1);
    OK(eoc_document_edit(document, &revision, edits, 4, NULL, &revision));
    OK(eoc_document_snapshot(document, &snapshot));
    result = read_cell(snapshot, table, 1);
    CHECK(result.state != EOC_CELL_CALCULATED && result.state != EOC_CELL_INPUT);
    OK(eoc_snapshot_release(snapshot));

    INIT(options);
    options.expected = revision;
    options.now = 45000;
    options.cell_limit = 10000;
    CHECK(eoc_document_recalculate_async(text, &options, &task) == EOC_UNSUPPORTED);
    OK(eoc_document_recalculate_async(document, &options, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(info);
    OK(eoc_task_info_get(task, &info));
    CHECK(info.status == EOC_OK && info.result == EOC_RESULT_REVISION && info.failed_cells == 0);
    CHECK(info.revision.calculation > revision.calculation && same(info.revision, current(document)));
    OK(eoc_task_release(task));
    OK(eoc_document_snapshot(document, &snapshot));
    result = read_cell(snapshot, table, 1);
    CHECK(result.state == EOC_CELL_CALCULATED && result.value_kind == EOC_VALUE_NUMBER && result.number == 42);
    result = read_cell(snapshot, table, 2);
    CHECK(result.value_kind == EOC_VALUE_TEXT && text_is(result.text, "n42"));
    result = read_cell(snapshot, table, 3);
    CHECK(result.state == EOC_CELL_INPUT && result.value_kind == EOC_VALUE_BOOLEAN && result.number == 1);

    /* The expected revision is no longer current. */
    OK(eoc_document_recalculate_async(document, &options, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(error);
    OK(eoc_task_error(task, &error));
    CHECK(error.status == EOC_STALE_REVISION && error.commit == EOC_COMMIT_NONE);
    OK(eoc_engine_close(engine));
}

static void views(void) {
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX);
    eoc_revision revision = current(document);
    uint64_t object = insert(document, "ab", &revision), count = 0;
    eoc_target target = object_target(object);
    eoc_view view = 0, other = 0;
    eoc_frame frame = 0, later = 0;
    eoc_viewport viewport;
    eoc_draw draw;
    eoc_hit hit;
    eoc_rect area = {0, 0, 40, 30};
    eoc_buffer pixels = 0;
    eoc_bytes bytes;
    eoc_tile tile;
    eoc_selection selection;
    const uint8_t *pixel;

    OK(eoc_view_attach(document, 9525u * 400u, 9525u * 300u, &view));
    OK(eoc_view_attach(document, 9525u * 400u, 9525u * 300u, &other));
    CHECK(eoc_view_attach(document, 0, 1, &frame) == EOC_INVALID_ARGUMENT);
    OK(eoc_view_select_text(view, &revision, &target, 1, EOC_SELECT_REPLACE));
    OK(eoc_view_type_text(view, &revision, "X", 1, &revision));
    INIT(selection);
    OK(eoc_view_selection(view, 0, &selection, &count));
    CHECK(count == 1 && selection.target.object == object && selection.anchor == 2 && selection.focus == 2);
    CHECK(eoc_view_selection(other, 0, &selection, &count) == EOC_INVALID_ARGUMENT && count == 0);
    OK(eoc_view_delete_text(view, &revision, EOC_DELETE_FORWARD, &revision));
    CHECK(eoc_view_delete_text(view, &revision, 9, &revision) == EOC_INVALID_ARGUMENT);

    INIT(viewport);
    viewport.width = 40;
    viewport.height = 30;
    viewport.zoom = 1;
    viewport.system_scale = 1;
    INIT(draw);
    draw.kind = EOC_DRAW_OVERLAY;
    draw.object = object;
    draw.role = EOC_OVERLAY_SELECTION;
    draw.rgba[0] = 255;
    draw.rgba[3] = 255;
    draw.right = 9525.0 * 20;
    draw.bottom = 9525.0 * 30;
    OK(eoc_view_frame(view, &viewport, &draw, 1, &frame));
    INIT(hit);
    OK(eoc_view_hit(view, frame, 5, 5, &hit));
    CHECK(hit.kind == EOC_HIT_OVERLAY && hit.role == EOC_OVERLAY_SELECTION && hit.object == object);
    OK(eoc_view_hit(view, frame, 35, 5, &hit));
    CHECK(hit.kind == EOC_HIT_NONE && hit.object == 0);
    INIT(tile);
    OK(eoc_frame_paint(frame, &area, &pixels, &tile));
    OK(eoc_buffer_data(pixels, &bytes));
    CHECK(tile.stride >= 160 && bytes.length == tile.stride * 30 && tile.premultiplied == 1);
    pixel = bytes.data + tile.stride * 10 + 10 * 4;
    CHECK(pixel[0] == 255 && pixel[1] == 0 && pixel[2] == 0 && pixel[3] == 255);
    pixel += 20 * 4;
    CHECK(pixel[3] == 0);
    draw.kind = 99;
    CHECK(eoc_view_frame(view, &viewport, &draw, 1, &later) == EOC_INVALID_ARGUMENT);
    insert(document, "later", &revision);
    CHECK(eoc_view_hit(view, frame, 5, 5, &hit) == EOC_STALE_REVISION);
    OK(eoc_document_close(document));
    OK(eoc_frame_release(frame));
    CHECK(eoc_view_type_text(view, &revision, "x", 1, &revision) == EOC_INVALID_HANDLE);
    OK(eoc_engine_close(engine));
    CHECK(pixel[3] == 0);
    OK(eoc_buffer_release(pixels));
}

typedef struct probe {
    counter calls, entered, released, running, finished, closed, exited, unknown, saved;
    counter hold;
    int action;
    eoc_engine engine;
    eoc_subscription own, other;
    eoc_document document;
    unsigned long thread;
    uint64_t sequence, affected, revision;
    eoc_status result;
    eoc_revision current;
} probe;

enum { LISTEN, REENTER, UNSUBSCRIBE_SELF, UNSUBSCRIBE_OTHER, REQUEST_CLOSE, CANCEL, BLOCK, REFUSE };

static eoc_status EOC_CALL on_event(void *context, const eoc_event *event) {
    probe *p = (probe *)context;
    CHECK(READ(p->released) == 0);
    CHECK(ADD(p->running) == 1);
    CHECK(event->size == sizeof(*event) && event->version == EOC_STRUCT_VERSION);
    CHECK(event->sequence > p->sequence && event->engine == p->engine);
    p->sequence = event->sequence;
    p->thread = thread_self();
    ADD(p->entered);
    if (event->kind == EOC_EVENT_TASK_FINISHED) {
        p->result = event->status;
    }
    if (event->kind == EOC_EVENT_DOCUMENT_CLOSED) {
        ADD(p->closed);
    }
    if (event->kind == EOC_EVENT_DOCUMENT_CHANGED) {
        p->current = event->current;
    }
    if (event->kind == EOC_EVENT_WORKER_SAVED) {
        p->result = event->status;
        p->affected = event->document;
        p->revision = event->current.revision;
        ADD(p->saved);
    }
    if (event->kind == EOC_EVENT_WORKER_EXITED) {
        if (event->commit == EOC_COMMIT_MAYBE) {
            CHECK(event->status == EOC_COMMIT_UNKNOWN);
            ADD(p->unknown);
        }
        p->affected = event->document;
        p->revision = event->current.revision;
        ADD(p->exited);
    }
    switch (p->action) {
    case REENTER:
        if (READ(p->calls) == 0) {
            eoc_revision revision = event->current;
            insert(p->document, "from the callback", &revision);
        }
        break;
    case UNSUBSCRIBE_SELF:
        OK(eoc_unsubscribe(p->own));
        CHECK(READ(p->released) == 0);
        CHECK(eoc_unsubscribe(p->own) == EOC_INVALID_HANDLE);
        break;
    case UNSUBSCRIBE_OTHER:
        if (p->other) {
            OK(eoc_unsubscribe(p->other));
            p->other = 0;
        }
        break;
    case REQUEST_CLOSE:
        CHECK(eoc_engine_close(p->engine) == EOC_PENDING);
        CHECK(eoc_engine_close(p->engine) == EOC_PENDING);
        OK(eoc_engine_request_close(p->engine));
        CHECK(READ(p->released) == 0);
        break;
    case CANCEL:
        if (event->kind == EOC_EVENT_TASK_PROGRESS) {
            OK(eoc_task_cancel(event->subject));
        }
        break;
    case BLOCK:
        while (READ(p->hold) == 0) {
            pause_ms(1);
        }
        break;
    default:
        break;
    }
    ADD(p->calls);
#if defined(_WIN32)
    InterlockedDecrement(&p->running);
#else
    __atomic_sub_fetch(&p->running, 1, __ATOMIC_SEQ_CST);
#endif
    return p->action == REFUSE ? EOC_CANCELLED : EOC_OK;
}

static void EOC_CALL on_release(void *context) {
    probe *p = (probe *)context;
    CHECK(READ(p->running) == 0);
    CHECK(ADD(p->released) == 1);
}

static void subscribe(eoc_engine engine, probe *p, int action, uint32_t events) {
    eoc_subscription_options options;
    memset(p, 0, sizeof(*p));
    p->engine = engine;
    p->action = action;
    INIT(options);
    options.events = events;
    options.callback = on_event;
    options.release = on_release;
    options.context = p;
    OK(eoc_engine_subscribe(engine, &options, &p->own));
}

static void end_subscription(void *context) {
    probe *p = (probe *)context;
    OK(eoc_unsubscribe(p->own));
    CHECK(READ(p->released) == 1);
    ADD(p->finished);
}

static void end_engine(void *context) {
    probe *p = (probe *)context;
    OK(eoc_engine_close(p->engine));
    CHECK(READ(p->released) == 1);
    ADD(p->finished);
}

static void callbacks(void) {
    const uint32_t changed = EOC_EVENT_DOCUMENT_CHANGED;
    probe a, b;
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX);
    eoc_revision revision = current(document);
    eoc_subscription_options options;
    eoc_engine_info info;
    thread_id thread;
    long calls;

    /* An edit made in the callback is seen by the same subscription. */
    subscribe(engine, &a, REENTER, changed);
    a.document = document;
    insert(document, "one", &revision);
    UNTIL(READ(a.calls) == 2);
    revision = current(document);
    CHECK(same(a.current, revision) && a.thread != thread_self());
    OK(eoc_unsubscribe(a.own));
    CHECK(READ(a.released) == 1 && eoc_unsubscribe(a.own) == EOC_INVALID_HANDLE);
    insert(document, "two", &revision);

    /* A subscription ended in its own callback gets no further event. */
    subscribe(engine, &a, UNSUBSCRIBE_SELF, changed);
    subscribe(engine, &b, LISTEN, changed);
    insert(document, "three", &revision);
    UNTIL(READ(a.released) == 1);
    insert(document, "four", &revision);
    UNTIL(same(b.current, revision) && READ(b.running) == 0);
    CHECK(READ(a.calls) == 1);

    /* Another subscription ended in a callback. */
    subscribe(engine, &a, UNSUBSCRIBE_OTHER, changed);
    a.other = b.own;
    insert(document, "five", &revision);
    UNTIL(READ(a.calls) >= 1);
    CHECK(READ(b.released) == 1);
    OK(eoc_unsubscribe(a.own));

    /* Ending a subscription from another thread waits for its running callback. */
    subscribe(engine, &a, BLOCK, changed);
    insert(document, "six", &revision);
    UNTIL(READ(a.entered) == 1);
    thread = thread_run(end_subscription, &a);
    pause_ms(100);
    CHECK(READ(a.finished) == 0 && READ(a.released) == 0);
    /* No library lock is held while the callback runs. */
    insert(document, "seven", &revision);
    ADD(a.hold);
    thread_join(thread);
    CHECK(READ(a.calls) == 1 && READ(a.released) == 1);

    /* A callback that reports a failure ends its subscription only. */
    subscribe(engine, &a, REFUSE, changed);
    insert(document, "eight", &revision);
    UNTIL(READ(a.released) == 1);
    INIT(info);
    OK(eoc_engine_info_get(engine, &info));
    CHECK(info.failed_callbacks == 1 && info.subscriptions == 0 && info.documents == 1);
    OK(eoc_unsubscribe(a.own));
    CHECK(READ(a.released) == 1);

    /* A refused subscription never uses its context. */
    memset(&b, 0, sizeof(b));
    INIT(options);
    options.events = 1u << 30;
    options.callback = on_event;
    options.release = on_release;
    options.context = &b;
    CHECK(eoc_engine_subscribe(engine, &options, &b.own) == EOC_INVALID_ARGUMENT);
    options.events = changed;
    options.callback = NULL;
    CHECK(eoc_engine_subscribe(engine, &options, &b.own) == EOC_INVALID_ARGUMENT);
    CHECK(READ(b.released) == 0);

    /* Closing waits for a running callback, and nothing runs afterwards. */
    subscribe(engine, &a, BLOCK, changed | EOC_EVENT_DOCUMENT_CLOSED);
    insert(document, "nine", &revision);
    UNTIL(READ(a.entered) == 1);
    thread = thread_run(end_engine, &a);
    UNTIL((OK(eoc_engine_info_get(engine, &info)), info.closing));
    pause_ms(100);
    CHECK(READ(a.finished) == 0);
    CHECK(eoc_document_create(engine, EOC_FORMAT_DOCX, 0, &document) == EOC_CANCELLED);
    ADD(a.hold);
    thread_join(thread);
    CHECK(READ(a.closed) == 1);
    calls = READ(a.calls);
    pause_ms(100);
    CHECK(READ(a.calls) == calls && READ(a.released) == 1);

    /* Closing requested in a callback does not wait for that callback. */
    engine = engine_new(1);
    document = document_new(engine, EOC_FORMAT_DOCX);
    revision = current(document);
    subscribe(engine, &a, REQUEST_CLOSE, changed);
    insert(document, "ten", &revision);
    UNTIL(READ(a.released) == 1);
    INIT(info);
    OK(eoc_engine_info_get(engine, &info));
    CHECK(info.closing == 1 && info.documents == 0);
    OK(eoc_engine_close(engine));
    CHECK(READ(a.calls) == 1 && READ(a.released) == 1);
}

static void cancelling(void) {
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_XLSX);
    uint64_t table = first_table(document);
    eoc_revision revision = current(document);
    eoc_edit *edits = (eoc_edit *)malloc(CELLS * sizeof(*edits));
    char(*texts)[401] = (char(*)[401])malloc(CELLS * 401);
    eoc_snapshot snapshot = 0;
    eoc_task tasks[3];
    eoc_task_info info;
    eoc_handle nothing = 0;
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    eoc_open_options options;
    probe p;
    unsigned seed = 7;
    int i, j;

    CHECK(edits != NULL && texts != NULL);
    for (i = 0; i < CELLS; i++) {
        for (j = 0; j < 400; j++) {
            seed = seed * 1103515245u + 12345u;
            texts[i][j] = (char)('a' + (seed >> 16) % 26);
        }
        texts[i][400] = 0;
        edits[i] = cell(table, (uint32_t)i / 20, (uint32_t)i % 20, EOC_VALUE_TEXT, texts[i], 0);
    }
    OK(eoc_document_edit(document, &revision, edits, CELLS, NULL, &revision));
    free(edits);
    free(texts);
    OK(eoc_document_snapshot(document, &snapshot));
    for (i = 0; i < 3; i++) {
        OK(eoc_document_save_async(document, snapshot, EOC_SAVE_NEW_FILE, &tasks[i]));
    }
    OK(eoc_snapshot_release(snapshot));
    OK(eoc_task_cancel(tasks[1]));
    CHECK(eoc_task_wait(tasks[2], 0) == EOC_PENDING);
    CHECK(eoc_task_take(tasks[2], &nothing) == EOC_PENDING);
    for (i = 0; i < 3; i++) {
        OK(eoc_task_wait(tasks[i], EOC_WAIT_FOREVER));
        INIT(info);
        OK(eoc_task_info_get(tasks[i], &info));
        CHECK(info.status == (i == 1 ? EOC_CANCELLED : EOC_OK));
        CHECK(i == 1 || (info.checkpoints > 1 && info.written_bytes > 0 && info.running_ns > 0));
    }
    CHECK(eoc_task_take(tasks[1], &nothing) == EOC_CANCELLED);
    OK(eoc_task_take(tasks[0], &buffer));
    OK(eoc_buffer_data(buffer, &bytes));

    /* Cancelled from the progress callback of the running task. */
    subscribe(engine, &p, CANCEL, EOC_EVENT_TASK_PROGRESS | EOC_EVENT_TASK_FINISHED);
    INIT(options);
    options.data = bytes.data;
    options.length = bytes.length;
    OK(eoc_document_open_async(engine, &options, &tasks[1]));
    OK(eoc_task_wait(tasks[1], EOC_WAIT_FOREVER));
    INIT(info);
    OK(eoc_task_info_get(tasks[1], &info));
    CHECK(info.status == EOC_CANCELLED && info.result == EOC_RESULT_NONE);
    OK(eoc_unsubscribe(p.own));

    /* Closing the engine cancels what still runs. */
    OK(eoc_document_open_async(engine, &options, &tasks[1]));
    OK(eoc_engine_close(engine));
    CHECK(eoc_task_info_get(tasks[1], &info) == EOC_INVALID_HANDLE);
    OK(eoc_buffer_release(buffer));
}

/* Quotas, what an engine and a task hold, and a limit that refuses work without changing anything. */
static void quotas(void) {
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX), other = 0;
    eoc_revision revision = current(document);
    eoc_quotas limits, read;
    eoc_engine_usage usage;
    eoc_task_usage task_usage;
    eoc_snapshot snapshot = 0;
    eoc_task task = 0;
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    eoc_edit edit;
    eoc_error error;
    uint64_t model = 0, held;
    uint32_t category;

    INIT(limits);
    OK(eoc_engine_quotas_get(engine, &limits));
    CHECK(limits.memory == 0 && limits.document_memory == 0 && limits.task_memory == 0 && limits.high == 0);
    insert(document, "counted", &revision);
    INIT(usage);
    OK(eoc_engine_usage_get(engine, &usage));
    CHECK(usage.memory > 0 && usage.peak_memory >= usage.memory && usage.pressure == EOC_PRESSURE_NONE);
    for (category = EOC_MEMORY_PACKAGE; category <= EOC_MEMORY_TEMPORARY_DISK; category++) {
        OK(eoc_engine_category_usage(engine, category, &model));
    }
    OK(eoc_engine_category_usage(engine, EOC_MEMORY_MODEL, &model));
    CHECK(model > 0 && model <= usage.memory);
    CHECK(eoc_engine_category_usage(engine, 0, &model) == EOC_INVALID_ARGUMENT);
    CHECK(eoc_engine_category_usage(engine, EOC_MEMORY_TEMPORARY_DISK + 1, &model) == EOC_INVALID_ARGUMENT);

    /* A result counts until its buffer is released. */
    OK(eoc_document_snapshot(document, &snapshot));
    OK(eoc_document_save_async(document, snapshot, EOC_SAVE_NEW_FILE, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    OK(eoc_task_take(task, &buffer));
    OK(eoc_buffer_data(buffer, &bytes));
    INIT(task_usage);
    OK(eoc_task_usage_get(task, &task_usage));
    held = task_usage.held_bytes;
    CHECK(held >= bytes.length && task_usage.peak_bytes >= held && !task_usage.cancel_requested);
    model = bytes.length;
    OK(eoc_buffer_release(buffer));
    OK(eoc_task_usage_get(task, &task_usage));
    CHECK(task_usage.held_bytes == held - model);
    OK(eoc_task_release(task));
    OK(eoc_snapshot_release(snapshot));

    /* Nothing fits any more. What is open stays as it is. */
    limits.memory = 1;
    limits.reserved_memory = 2;
    CHECK(eoc_engine_quotas_set(engine, &limits) == EOC_INVALID_ARGUMENT);
    INIT(read);
    OK(eoc_engine_quotas_get(engine, &read));
    CHECK(read.memory == 0 && read.reserved_memory == 0);
    limits.reserved_memory = 0;
    OK(eoc_engine_quotas_set(engine, &limits));
    OK(eoc_engine_quotas_get(engine, &read));
    CHECK(read.memory == 1 && read.high == 1 && read.low == 1);
    CHECK(eoc_document_create(engine, EOC_FORMAT_DOCX, EOC_VARIANT_DEFAULT, &other) == EOC_RESOURCE_LIMIT && other == 0);
    error = last_error();
    CHECK(key_is(&error, "memory.limit") && error.expected == 1 && error.commit == EOC_COMMIT_NONE);
    INIT(edit);
    edit.kind = EOC_EDIT_INSERT_PARAGRAPH;
    edit.text = "refused";
    edit.text_length = 7;
    CHECK(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision) == EOC_RESOURCE_LIMIT);
    CHECK(same(current(document), revision));
    limits.memory = 0;
    OK(eoc_engine_quotas_set(engine, &limits));
    insert(document, "fits again", &revision);

    CHECK(eoc_engine_memory_pressure(engine, 2) == EOC_INVALID_ARGUMENT);
    OK(eoc_engine_memory_pressure(engine, 1));
    OK(eoc_engine_usage_get(engine, &usage));
    CHECK(usage.pressure != EOC_PRESSURE_NONE && usage.pressure <= EOC_PRESSURE_TEMPORARY_STORAGE);
    OK(eoc_engine_memory_pressure(engine, 0));
    OK(eoc_engine_close(engine));
}

static uint8_t *read_file(const char *path, size_t *length) {
    FILE *file = fopen(path, "rb");
    uint8_t *data = (uint8_t *)malloc(1 << 20);
    CHECK(file != NULL && data != NULL);
    *length = fread(data, 1, 1 << 20, file);
    CHECK(*length > 0 && *length < (1 << 20));
    fclose(file);
    return data;
}

static void files(const char *path) {
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX);
    eoc_revision revision = current(document);
    eoc_open_options options;
    eoc_buffer buffer;
    eoc_bytes bytes;
    eoc_task task = 0;
    probe p;
    FILE *file = fopen(path, "wb");

    insert(document, "on disk", &revision);
    buffer = save(document, EOC_SAVE_NEW_FILE);
    OK(eoc_buffer_data(buffer, &bytes));
    CHECK(file != NULL && fwrite(bytes.data, 1, (size_t)bytes.length, file) == bytes.length);
    CHECK(fclose(file) == 0);
    OK(eoc_buffer_release(buffer));
    OK(eoc_document_close(document));

    subscribe(engine, &p, LISTEN, EOC_EVENT_DOCUMENT_CLOSED);
    file = fopen(path, "rb");
    CHECK(file != NULL);
    INIT(options);
    options.source = EOC_SOURCE_FILE;
#if defined(_WIN32)
    options.file = (int64_t)_get_osfhandle(_fileno(file));
#else
    options.file = fileno(file);
#endif
    OK(eoc_document_open_async(engine, &options, &task));
    CHECK(fclose(file) == 0);
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    OK(eoc_task_take(task, &document));
    CHECK(save(document, EOC_SAVE_ORIGINAL) == 0);
    revision = current(document);
    insert(document, "more", &revision);
    buffer = save(document, EOC_SAVE_ORIGINAL);
    CHECK(buffer != 0);
    OK(eoc_buffer_release(buffer));
#if defined(_WIN32)
    CHECK(remove(path) != 0);
#endif
    OK(eoc_document_close(document));
    UNTIL(READ(p.closed) == 1);
    CHECK(remove(path) == 0);

    /* Descriptor 0 is the null device here, and 0 is no handle on Windows. */
    options.file = 0;
    CHECK(eoc_document_open(engine, &options, &document) == EOC_INVALID_ARGUMENT);
    options.file = -1;
    CHECK(eoc_document_open(engine, &options, &document) == EOC_INVALID_ARGUMENT);
    OK(eoc_engine_close(engine));
}

/* Moving, removing and selecting objects, and a font that makes earlier frames stale. */
static void objects(const char *path) {
    eoc_engine engine = engine_new(1);
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX);
    eoc_revision revision = current(document), stale;
    uint64_t first = insert(document, "first", &revision), second = insert(document, "second", &revision), count = 0;
    eoc_target target = object_target(second), missing = object_target(second + 1000000);
    eoc_snapshot snapshot = 0;
    eoc_snapshot_info before, after;
    eoc_object_info object;
    eoc_selection selection;
    eoc_view view = 0;
    eoc_viewport viewport;
    eoc_frame frame = 0;
    eoc_hit hit;
    eoc_edit edit;
    size_t length = 0;
    uint8_t *font = read_file(path, &length);

    OK(eoc_document_snapshot(document, &snapshot));
    INIT(before);
    OK(eoc_snapshot_info_get(snapshot, &before));
    OK(eoc_snapshot_release(snapshot));
    INIT(edit);
    edit.kind = EOC_EDIT_MOVE_OBJECT;
    edit.target = target;
    OK(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision));
    edit.start = before.object_count;
    CHECK(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision) == EOC_INVALID_ARGUMENT);
    INIT(edit);
    edit.kind = EOC_EDIT_REMOVE_OBJECT;
    edit.target = object_target(first);
    stale = revision;
    OK(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision));
    CHECK(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision) == EOC_INVALID_ARGUMENT);
    OK(eoc_document_snapshot(document, &snapshot));
    INIT(after);
    OK(eoc_snapshot_info_get(snapshot, &after));
    INIT(object);
    OK(eoc_snapshot_object(snapshot, 0, &object));
    CHECK(object.object == second && after.object_count == before.object_count - 1);

    OK(eoc_view_attach(document, 9525u * 400u, 9525u * 300u, &view));
    OK(eoc_view_select_text(view, &revision, &target, 0, EOC_SELECT_REPLACE));
    CHECK(eoc_view_select(view, &stale, &target, EOC_SELECT_REPLACE) == EOC_STALE_REVISION);
    CHECK(eoc_view_select(view, &revision, &missing, EOC_SELECT_REPLACE) == EOC_INVALID_ARGUMENT);
    CHECK(eoc_view_select(view, &revision, &target, 9) == EOC_INVALID_ARGUMENT);
    INIT(selection);
    OK(eoc_view_selection(view, 0, &selection, &count));
    CHECK(count == 1);
    OK(eoc_view_select(view, &revision, &target, EOC_SELECT_REPLACE));
    CHECK(eoc_view_selection(view, 0, &selection, &count) == EOC_INVALID_ARGUMENT && count == 0);

    INIT(viewport);
    viewport.width = 40;
    viewport.height = 30;
    viewport.zoom = 1;
    viewport.system_scale = 1;
    OK(eoc_view_frame(view, &viewport, NULL, 0, &frame));
    INIT(hit);
    CHECK(eoc_document_add_font(document, (const uint8_t *)"not a font", 10) == EOC_CORRUPT);
    OK(eoc_view_hit(view, frame, 5, 5, &hit));
    OK(eoc_document_add_font(document, font, length));
    free(font);
    CHECK(eoc_view_hit(view, frame, 5, 5, &hit) == EOC_STALE_REVISION);
    OK(eoc_view_frame(view, &viewport, NULL, 0, &frame));
    OK(eoc_document_set_chart_word(document, EOC_CHART_WORD_TITLE, "Title", 5));
    CHECK(eoc_view_hit(view, frame, 5, 5, &hit) == EOC_STALE_REVISION);
    CHECK(eoc_document_set_chart_word(document, EOC_CHART_WORD_TOTAL, "\xff", 1) != EOC_OK);
    CHECK(eoc_document_set_chart_word(document, 0, "Title", 5) == EOC_INVALID_ARGUMENT);
    OK(eoc_view_frame(view, &viewport, NULL, 0, &frame));
    OK(eoc_view_hit(view, frame, 5, 5, &hit));
    OK(eoc_engine_close(engine));
}

static void credentials(const char *path) {
    eoc_engine engine = engine_new(1);
    eoc_open_options options;
    eoc_document document = 0;
    eoc_task task = 0;
    size_t length = 0;
    char secret[] = "test-only";
    uint8_t *data = read_file(path, &length);
    INIT(options);
    options.data = data;
    options.length = length;
    CHECK(eoc_document_open(engine, &options, &document) == EOC_PASSWORD_REQUIRED);
    options.credential = (const uint8_t *)"wrong";
    options.credential_length = 5;
    CHECK(eoc_document_open(engine, &options, &document) == EOC_INVALID_PASSWORD);
    options.credential = (const uint8_t *)secret;
    options.credential_length = strlen(secret);
    OK(eoc_document_open_async(engine, &options, &task));
    memset(secret, 0, sizeof(secret));
    memset(data, 0, length);
    free(data);
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    OK(eoc_task_take(task, &document));
    CHECK(document != 0);
    OK(eoc_engine_close(engine));
}

/* Stop the process without letting it exit, then end it like the system would. */
static void suspend_process(uint32_t process) {
#if defined(_WIN32)
    THREADENTRY32 entry;
    HANDLE list = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
    int found = 0;
    CHECK(list != INVALID_HANDLE_VALUE);
    entry.dwSize = sizeof(entry);
    CHECK(Thread32First(list, &entry));
    do {
        if (entry.th32OwnerProcessID == process) {
            HANDLE thread = OpenThread(THREAD_SUSPEND_RESUME, FALSE, entry.th32ThreadID);
            CHECK(thread != NULL && SuspendThread(thread) != (DWORD)-1);
            CloseHandle(thread);
            found++;
        }
    } while (Thread32Next(list, &entry));
    CloseHandle(list);
    CHECK(found > 0);
#else
    CHECK(kill((pid_t)process, SIGSTOP) == 0);
#endif
}

static void abort_process(uint32_t process) {
#if defined(_WIN32)
    HANDLE handle = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, FALSE, process);
    CHECK(handle != NULL && TerminateProcess(handle, 3));
    CHECK(WaitForSingleObject(handle, 10000) == WAIT_OBJECT_0);
    CloseHandle(handle);
#else
    CHECK(kill((pid_t)process, SIGKILL) == 0);
#endif
}

typedef struct { eoc_worker worker; uint64_t document; uint64_t revision; eoc_status status; eoc_error error; counter started; } pending_edit;

static void edit_worker(void *context) {
    pending_edit *edit = (pending_edit *)context;
    eoc_worker_state state;
    INIT(state);
    ADD(edit->started);
    edit->status = eoc_worker_execute(edit->worker, edit->document, edit->revision, EOC_WORKER_INSERT_PARAGRAPH, "lost", 4, &state);
    edit->error = last_error();
}

static void workers(const char *program, const char *file) {
    eoc_engine engine = engine_new(1);
    eoc_worker_options options;
    eoc_worker worker = 0;
    eoc_worker_info info;
    eoc_worker_state state;
    uint64_t document = 0;
    uint64_t blank;
    uint32_t first;
    char directory[1024];
    pending_edit edit;
    thread_id thread;
    probe p;

    INIT(options);
    options.program = "missing-program";
    options.program_length = 15;
    options.app = EOC_APP_DOC;
    CHECK(eoc_worker_start(engine, &options, &worker) == EOC_INVALID_ARGUMENT && worker == 0);
    CHECK(snprintf(directory, sizeof(directory), "%s.worker", file) < (int)sizeof(directory));
    options.directory = directory;
    options.directory_length = strlen(directory);
    CHECK(eoc_worker_start(engine, &options, &worker) == EOC_IO_ERROR && worker == 0);
    options.program = program;
    options.program_length = strlen(program);
    subscribe(engine, &p, LISTEN, EOC_EVENT_WORKER_EXITED);
    OK(eoc_worker_start(engine, &options, &worker));
    INIT(info);
    OK(eoc_worker_info_get(worker, &info));
    CHECK(info.running && info.process_id != 0);
    first = info.process_id;
    OK(eoc_worker_open(worker, &document));
    INIT(state);
    OK(eoc_worker_execute(worker, document, 0, EOC_WORKER_INSPECT, NULL, 0, &state));
    CHECK(state.revision == 0 && state.document == document);
    blank = state.object_count;
    OK(eoc_worker_execute(worker, document, 0, EOC_WORKER_INSERT_PARAGRAPH, "kept", 4, &state));
    CHECK(state.revision == 1 && state.object_count == blank + 1 && state.document == document);
    OK(eoc_worker_write_point(worker, document));
    CHECK(eoc_worker_execute(worker, document, 0, EOC_WORKER_UNDO, NULL, 0, &state) == EOC_STALE_REVISION);
    CHECK(eoc_worker_execute(worker, document + 1, 1, EOC_WORKER_INSPECT, NULL, 0, &state) == EOC_INVALID_HANDLE);

    /* Aborted while idle: reported without a call. */
    abort_process(first);
    UNTIL(READ(p.exited) == 1);
    CHECK(p.affected == document && p.revision == 1 && READ(p.unknown) == 0);
    OK(eoc_worker_info_get(worker, &info));
    CHECK(!info.running && info.process_id == 0);
    CHECK(eoc_worker_execute(worker, document, 1, EOC_WORKER_INSPECT, NULL, 0, &state) == EOC_INVALID_HANDLE);
    OK(eoc_worker_recover(worker, &state));
    CHECK(state.document == document && state.object_count == blank + 1);
    OK(eoc_worker_info_get(worker, &info));
    CHECK(info.running && info.process_id != first);

    /* Aborted during an edit: the outcome is unknown and nothing is repeated. */
    memset(&edit, 0, sizeof(edit));
    edit.worker = worker;
    edit.document = document;
    edit.revision = state.revision;
    suspend_process(info.process_id);
    thread = thread_run(edit_worker, &edit);
    UNTIL(READ(edit.started) == 1);
    pause_ms(300);
    abort_process(info.process_id);
    thread_join(thread);
    CHECK(edit.status == EOC_COMMIT_UNKNOWN && edit.error.commit == EOC_COMMIT_MAYBE && !edit.error.retryable);
    UNTIL(READ(p.exited) == 2);
    CHECK(READ(p.unknown) == 1 && p.affected == document);
    OK(eoc_worker_recover(worker, &state));
    CHECK(state.document == document && state.object_count == blank + 1);
    OK(eoc_worker_recover(worker, &state));
    CHECK(state.document == 0);
    CHECK(eoc_worker_close_document(worker, document) == EOC_UNSAVED);
    OK(eoc_worker_discard_document(worker, document));
    CHECK(eoc_worker_close_document(worker, document) == EOC_INVALID_HANDLE);
    OK(eoc_worker_close(worker));
    CHECK(eoc_worker_close(worker) == EOC_INVALID_HANDLE);

    /* A worker still open is ended by the engine. */
    OK(eoc_worker_start(engine, &options, &worker));
    OK(eoc_engine_close(engine));
    CHECK(eoc_worker_info_get(worker, &info) == EOC_INVALID_HANDLE);
}

static eoc_status open_in(eoc_worker worker, const char *path, const char *secret, uint64_t *document) {
    eoc_worker_file_options options;
    INIT(options);
    options.path = path;
    options.path_length = strlen(path);
    options.credential = (const uint8_t *)secret;
    options.credential_length = secret == NULL ? 0 : strlen(secret);
    return eoc_worker_open_file(worker, &options, document);
}

static uint64_t add_in(eoc_worker worker, uint64_t document, uint64_t revision, const char *text) {
    eoc_worker_state state;
    INIT(state);
    OK(eoc_worker_execute(worker, document, revision, EOC_WORKER_INSERT_PARAGRAPH, text, strlen(text), &state));
    return state.revision;
}

static void write_file(const char *path, const uint8_t *data, size_t length) {
    FILE *file = fopen(path, "wb");
    CHECK(file != NULL && fwrite(data, 1, length, file) == length && fclose(file) == 0);
}

/* A text document made in this process, as a file of its own. */
static uint8_t *make_file(eoc_engine engine, const char *path, size_t *length) {
    eoc_document document = document_new(engine, EOC_FORMAT_DOCX);
    eoc_revision revision = current(document);
    eoc_buffer buffer;
    eoc_bytes bytes;
    insert(document, "on disk", &revision);
    buffer = save(document, EOC_SAVE_NEW_FILE);
    OK(eoc_buffer_data(buffer, &bytes));
    write_file(path, bytes.data, (size_t)bytes.length);
    OK(eoc_buffer_release(buffer));
    OK(eoc_document_close(document));
    return read_file(path, length);
}

/* Files of a worker: opening, saving, a file that another program changed, and what an earlier process left behind. */
static void worker_files(const char *program, const char *encrypted, const char *file) {
    eoc_engine engine = engine_new(1);
    eoc_worker_options options;
    eoc_worker worker = 0;
    eoc_worker_document_info info;
    eoc_worker_lost lost;
    eoc_bytes bytes;
    eoc_error error;
    probe p;
    uint64_t document = 0, again = 0, secret = 0, blank = 0, revision, branch[2];
    uint32_t settled = 0, found = 0, locked = 0;
    char directory[1024], path[1024], sealed[1024];
    size_t length = 0, sealed_length = 0;
    uint8_t *original = make_file(engine, file, &length), *copy = read_file(encrypted, &sealed_length);

    CHECK(snprintf(directory, sizeof(directory), "%s.files", file) < (int)sizeof(directory));
    CHECK(snprintf(path, sizeof(path), "%s.copy.docx", file) < (int)sizeof(path));
    CHECK(snprintf(sealed, sizeof(sealed), "%s.sealed.docx", file) < (int)sizeof(sealed));
    write_file(sealed, copy, sealed_length);
    INIT(options);
    options.program = program;
    options.program_length = strlen(program);
    options.directory = directory;
    options.directory_length = strlen(directory);
    options.app = EOC_APP_DOC;
    subscribe(engine, &p, LISTEN, EOC_EVENT_WORKER_SAVED);
    OK(eoc_worker_start(engine, &options, &worker));
    INIT(lost);
    OK(eoc_worker_recover_lost(worker, &lost));
    CHECK(lost.branch[0] == 0 && lost.branch[1] == 0 && lost.document == 0 && lost.path == 0);

    CHECK(open_in(worker, path, NULL, &document) == EOC_IO_ERROR && document == 0);
    OK(open_in(worker, file, NULL, &document));
    OK(open_in(worker, file, NULL, &again));
    CHECK(document != 0 && again == document);
    INIT(info);
    OK(eoc_worker_document_info_get(worker, document, &info));
    CHECK(info.document == document && info.has_file && !info.modified && !info.read_only);
    CHECK(info.recovered == EOC_RECOVERED_NONE && !info.unsettled);
    revision = add_in(worker, document, info.revision.revision, "typed");

    /* Closing refuses to lose the change, and the document stays usable. */
    CHECK(eoc_worker_close_document(worker, document) == EOC_UNSAVED);
    error = last_error();
    CHECK(key_is(&error, "recovery.unsaved") && error.commit == EOC_COMMIT_NONE);
    OK(eoc_worker_document_info_get(worker, document, &info));
    CHECK(info.modified && info.revision.revision == revision && info.saved_revision < revision);
    OK(eoc_worker_save(worker, document, &info));
    CHECK(!info.modified && info.saved_revision == revision);

    /* Another program replaced the content. Its version stays until the caller says otherwise. */
    revision = add_in(worker, document, revision, "ours");
    write_file(file, original, length);
    CHECK(eoc_worker_save(worker, document, &info) == EOC_CONFLICT);
    error = last_error();
    CHECK(key_is(&error, "conflict.changed"));
    OK(eoc_worker_settle(worker, document, &settled));
    CHECK(settled == EOC_SAVE_NOT_COMMITTED);
    CHECK(eoc_worker_save_as(worker, document, file, strlen(file), 2, &info) == EOC_INVALID_ARGUMENT);
    OK(eoc_worker_save_as(worker, document, path, strlen(path), 0, &info));
    CHECK(info.has_file && !info.modified && info.saved_revision == revision);
    CHECK(eoc_worker_save_as(worker, document, file, strlen(file), 0, &info) == EOC_CONFLICT);
    error = last_error();
    CHECK(key_is(&error, "target.exists"));
    OK(eoc_worker_save_as(worker, document, file, strlen(file), 1, &info));

    /* Automatic saves tell how they ended. A document without a file has nowhere to go. */
    OK(eoc_worker_open(worker, &blank));
    CHECK(eoc_worker_set_autosave(worker, blank, 100) == EOC_CONFLICT);
    OK(eoc_worker_document_info_get(worker, blank, &info));
    CHECK(!info.has_file);
    CHECK(eoc_worker_save(worker, blank, &info) == EOC_READ_ONLY);
    OK(eoc_worker_discard_document(worker, blank));
    OK(eoc_worker_set_autosave(worker, document, 100));
    revision = add_in(worker, document, revision, "automatic");
    UNTIL(READ(p.saved) == 1);
    CHECK(p.result == EOC_OK && p.affected == document && p.revision == revision);
    OK(eoc_worker_document_info_get(worker, document, &info));
    CHECK(!info.modified);
    OK(eoc_worker_set_autosave(worker, document, 0));

    CHECK(open_in(worker, sealed, NULL, &secret) == EOC_PASSWORD_REQUIRED);
    CHECK(open_in(worker, sealed, "wrong", &secret) == EOC_INVALID_PASSWORD && secret == 0);
    OK(open_in(worker, sealed, "test-only", &secret));

    /* Ended with unsaved changes: the next worker takes them over, the encrypted one only with its credential. */
    add_in(worker, document, revision, "left behind");
    add_in(worker, secret, 0, "left behind");
    OK(eoc_worker_close(worker));
    OK(eoc_worker_start(engine, &options, &worker));
    for (;;) {
        INIT(lost);
        OK(eoc_worker_recover_lost(worker, &lost));
        if (lost.branch[0] == 0 && lost.branch[1] == 0) break;
        CHECK(lost.path != 0);
        OK(eoc_buffer_data(lost.path, &bytes));
        CHECK(bytes.length > 5 && memcmp(bytes.data + bytes.length - 5, ".docx", 5) == 0);
        OK(eoc_buffer_release(lost.path));
        if (lost.status == EOC_PASSWORD_REQUIRED) {
            CHECK(lost.document == 0);
            memcpy(branch, lost.branch, sizeof(branch));
            locked++;
            continue;
        }
        CHECK(lost.status == EOC_OK && lost.document != 0);
        OK(eoc_worker_document_info_get(worker, lost.document, &info));
        CHECK(info.recovered == EOC_RECOVERED_POINT && info.modified && !info.has_file);
        OK(eoc_worker_discard_document(worker, lost.document));
        found++;
    }
    CHECK(found == 1 && locked == 1);
    secret = 0;
    CHECK(eoc_worker_recover_branch(worker, branch, (const uint8_t *)"wrong", 5, &secret) == EOC_INVALID_PASSWORD);
    OK(eoc_worker_recover_branch(worker, branch, (const uint8_t *)"test-only", 9, &secret));
    OK(eoc_worker_document_info_get(worker, secret, &info));
    CHECK(secret != 0 && info.recovered == EOC_RECOVERED_POINT && info.modified);
    CHECK(eoc_worker_close_document(worker, secret) == EOC_UNSAVED);
    OK(eoc_worker_discard_document(worker, secret));
    OK(eoc_worker_close(worker));
    OK(eoc_engine_close(engine));
    free(original);
    free(copy);
}

static eoc_worker worker_new(eoc_engine engine, const char *program, const char *file, const char *name, uint32_t app) {
    eoc_worker_options options;
    eoc_worker worker = 0;
    char directory[1024];
    CHECK(snprintf(directory, sizeof(directory), "%s.%s", file, name) < (int)sizeof(directory));
    INIT(options);
    options.program = program;
    options.program_length = strlen(program);
    options.directory = directory;
    options.directory_length = strlen(directory);
    options.app = app;
    OK(eoc_worker_start(engine, &options, &worker));
    return worker;
}

static eoc_worker_document_info info_in(eoc_worker worker, uint64_t document) {
    eoc_worker_document_info info;
    INIT(info);
    OK(eoc_worker_document_info_get(worker, document, &info));
    return info;
}

static int reads(eoc_worker worker, uint64_t document, eoc_revision revision, eoc_target target, const char *expected) {
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    int equal;
    OK(eoc_worker_text(worker, document, &revision, &target, &buffer));
    OK(eoc_buffer_data(buffer, &bytes));
    equal = bytes.length == strlen(expected) && memcmp(bytes.data, expected, strlen(expected)) == 0;
    OK(eoc_buffer_release(buffer));
    return equal;
}

static eoc_edit paragraph_edit(uint32_t kind, uint64_t object, const char *text) {
    eoc_edit edit;
    INIT(edit);
    edit.kind = kind;
    edit.target.object = object;
    edit.text = text;
    edit.text_length = text ? strlen(text) : 0;
    return edit;
}

/* A text document in a worker: edits, reading, views and bytes that the program stores itself. */
static void worker_text(const char *program, const char *encrypted, const char *file, const char *font_path) {
    eoc_engine engine = engine_new(1);
    eoc_worker worker;
    eoc_worker_document_info info;
    eoc_worker_info process;
    eoc_worker_state state;
    eoc_worker_hit hit;
    eoc_worker_mark marks[2];
    eoc_object_info object;
    eoc_revision revision, before;
    eoc_edit edits[3];
    eoc_error error;
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    eoc_selection selection;
    eoc_viewport viewport;
    eoc_tile tile;
    eoc_open_options options;
    eoc_document again = 0;
    probe p;
    uint64_t document = 0, secret = 0, other = 0, view = 0, count = 0, objects[3] = {0, 0, 0};
    size_t length = 0, font_length = 0;
    uint8_t *sealed = read_file(encrypted, &length), *font;

    subscribe(engine, &p, LISTEN, EOC_EVENT_DOCUMENT_CHANGED | EOC_EVENT_WORKER_EXITED);
    worker = worker_new(engine, program, file, "text", EOC_APP_DOC);
    CHECK(eoc_worker_create(worker, EOC_FORMAT_XLSX, EOC_VARIANT_DEFAULT, &document) == EOC_INVALID_ARGUMENT);
    OK(eoc_worker_create(worker, EOC_FORMAT_ODT, EOC_VARIANT_ODF_1_3, &other));
    info = info_in(worker, other);
    CHECK(info.app == EOC_APP_DOC && info.format == EOC_FORMAT_ODT && info.variant == EOC_VARIANT_ODF_1_3);
    OK(eoc_worker_close_document(worker, other));
    OK(eoc_worker_create(worker, EOC_FORMAT_DOCX, EOC_VARIANT_DEFAULT, &document));
    info = info_in(worker, document);
    CHECK(info.input == EOC_INPUT_DOCUMENT && !info.can_undo && !info.modified);
    before = revision = info.revision;

    /* Several edits are one step, and the numbers of the new paragraphs come back in order. */
    edits[0] = paragraph_edit(EOC_EDIT_INSERT_PARAGRAPH, 0, "one");
    edits[1] = paragraph_edit(EOC_EDIT_INSERT_PARAGRAPH, 0, "two");
    OK(eoc_worker_edit(worker, document, &revision, edits, 2, objects, &revision));
    CHECK(objects[0] != 0 && objects[1] != 0 && objects[0] != objects[1]);
    CHECK(reads(worker, document, revision, object_target(objects[0]), "one"));
    CHECK(reads(worker, document, revision, object_target(objects[1]), "two"));
    UNTIL(READ(p.calls) == 1);
    CHECK(same(p.current, revision));
    CHECK(eoc_worker_edit(worker, document, &before, edits, 1, NULL, &revision) == EOC_STALE_REVISION);

    /* The second edit cannot be done, so the first one is not done either. */
    edits[0] = paragraph_edit(EOC_EDIT_REPLACE_TEXT, objects[0], "ONE");
    edits[0].end = 3;
    edits[1] = paragraph_edit(EOC_EDIT_REPLACE_TEXT, objects[1], "TWO");
    edits[1].end = 99;
    before = revision;
    CHECK(eoc_worker_edit(worker, document, &revision, edits, 2, NULL, &revision) != EOC_OK);
    error = last_error();
    CHECK(error.edit_index == 1 && error.commit == EOC_COMMIT_NONE && same(before, revision));
    CHECK(reads(worker, document, revision, object_target(objects[0]), "one"));
    edits[1].end = 3;
    edits[2] = paragraph_edit(EOC_EDIT_MOVE_OBJECT, objects[1], NULL);
    OK(eoc_worker_edit(worker, document, &revision, edits, 3, objects, &revision));
    CHECK(objects[2] == objects[1]);
    INIT(object);
    OK(eoc_worker_object(worker, document, &revision, 0, &object));
    CHECK(object.object == objects[1] && object.kind == EOC_OBJECT_PARAGRAPH);
    info = info_in(worker, document);
    CHECK(info.can_undo && !info.can_redo && info.modified && same(info.revision, revision));
    CHECK(eoc_worker_object(worker, document, &revision, info.object_count, &object) == EOC_INVALID_ARGUMENT);

    /* A view with a selection of its own. */
    OK(eoc_worker_view_attach(worker, document, 9525u * 400u, 9525u * 300u, &view));
    CHECK(eoc_worker_view_attach(worker, document, 0, 1, &other) == EOC_INVALID_ARGUMENT);
    edits[0].target = object_target(objects[1]);
    OK(eoc_worker_view_select_text(worker, document, view, &revision, &edits[0].target, 3, EOC_SELECT_REPLACE));
    OK(eoc_worker_view_type_text(worker, document, view, &revision, "!?", 2, &revision));
    OK(eoc_worker_view_delete_text(worker, document, view, &revision, EOC_DELETE_BACKWARD, &revision));
    CHECK(reads(worker, document, revision, object_target(objects[1]), "TWO!"));
    INIT(selection);
    OK(eoc_worker_view_selection(worker, document, view, 0, &selection, &count));
    CHECK(count == 1 && selection.target.object == objects[1] && selection.anchor == 4 && selection.focus == 4);
    CHECK(eoc_worker_view_selection(worker, document, view, 1, &selection, &count) == EOC_INVALID_ARGUMENT && count == 1);
    CHECK(eoc_worker_view_delete_text(worker, document, view, &revision, 9, &revision) == EOC_INVALID_ARGUMENT);
    CHECK(eoc_worker_view_show(worker, document, view, 0, &count) == EOC_UNSUPPORTED);
    INIT(viewport);
    viewport.width = 200;
    viewport.height = 120;
    viewport.zoom = 1;
    viewport.system_scale = 1;
    OK(eoc_worker_view_set_viewport(worker, document, view, &viewport));
    INIT(tile);
    CHECK(eoc_worker_view_paint(worker, document, view, &revision, &buffer, &tile) == EOC_UNSUPPORTED);
    font = read_file(font_path, &font_length);
    OK(eoc_worker_add_font(worker, document, font, font_length));
    free(font);
    OK(eoc_worker_view_paint(worker, document, view, &revision, &buffer, &tile));
    OK(eoc_buffer_data(buffer, &bytes));
    CHECK(tile.area.width == 200 && tile.area.height == 120 && tile.premultiplied == 1);
    CHECK(bytes.length == tile.stride * 120 && bytes.data[tile.stride * 60 + 100 * 4 + 3] == 255);
    OK(eoc_buffer_release(buffer));
    /* The caret is where a click on it finds the same place in the text. */
    INIT(marks[0]);
    INIT(marks[1]);
    OK(eoc_worker_view_marks(worker, document, view, &revision, NULL, 0, &count));
    CHECK(count == 1);
    OK(eoc_worker_view_marks(worker, document, view, &revision, marks, 2, &count));
    CHECK(count == 1 && marks[0].kind == EOC_OVERLAY_CARET && marks[0].target.object == 0 && marks[1].kind == 0);
    INIT(hit);
    OK(eoc_worker_view_hit(worker, document, view, (marks[0].corners[0] + marks[0].corners[4]) / 2, (marks[0].corners[1] + marks[0].corners[5]) / 2, &hit));
    CHECK(hit.kind == EOC_HIT_TEXT && hit.target.object == objects[1] && hit.offset == 4);
    OK(eoc_worker_view_select_text(worker, document, view, &revision, &edits[0].target, 1, EOC_SELECT_EXTEND));
    marks[1].size = 8;
    CHECK(eoc_worker_view_marks(worker, document, view, &revision, marks, 2, &count) == EOC_INVALID_ARGUMENT && count == 1);
    INIT(marks[1]);
    OK(eoc_worker_view_marks(worker, document, view, &revision, marks, 2, &count));
    CHECK(count == 2 && marks[1].kind == EOC_OVERLAY_SELECTION && marks[1].target.object == objects[1]);
    CHECK(marks[1].corners[2] > marks[1].corners[0] && marks[1].corners[5] > marks[1].corners[1]);
    INIT(hit);
    OK(eoc_worker_view_hit(worker, document, view, 150, 110, &hit));
    CHECK(hit.kind == EOC_HIT_NONE || hit.target.object != 0);

    /* The program stores the bytes itself and says so. Then nothing is left to lose. */
    OK(eoc_worker_encode(worker, document, &revision, &buffer));
    OK(eoc_buffer_data(buffer, &bytes));
    INIT(options);
    options.data = bytes.data;
    options.length = bytes.length;
    OK(eoc_document_open(engine, &options, &again));
    OK(eoc_document_close(again));
    OK(eoc_worker_mark_saved(worker, document, &revision));
    OK(eoc_worker_open_bytes(worker, bytes.data, bytes.length, NULL, 0, &other));
    OK(eoc_buffer_release(buffer));
    CHECK(!info_in(worker, document).modified);
    CHECK(info_in(worker, other).object_count == info.object_count);
    OK(eoc_worker_close_document(worker, other));
    CHECK(eoc_worker_open_bytes(worker, sealed, length, NULL, 0, &secret) == EOC_PASSWORD_REQUIRED);
    OK(eoc_worker_open_bytes(worker, sealed, length, (const uint8_t *)"test-only", 9, &secret));
    OK(eoc_worker_close_document(worker, secret));
    free(sealed);

    /* A view ends with its process. The document comes back without it. */
    OK(eoc_worker_write_point(worker, document));
    INIT(process);
    OK(eoc_worker_info_get(worker, &process));
    abort_process(process.process_id);
    UNTIL(READ(p.exited) == 1);
    INIT(state);
    OK(eoc_worker_recover(worker, &state));
    CHECK(state.document == document && state.object_count == info.object_count);
    CHECK(info_in(worker, document).recovered == EOC_RECOVERED_BYTES && !info_in(worker, document).modified);
    revision = info_in(worker, document).revision;
    CHECK(eoc_worker_view_type_text(worker, document, view, &revision, "x", 1, &revision) == EOC_INVALID_HANDLE);
    OK(eoc_worker_view_attach(worker, document, 9525u * 400u, 9525u * 300u, &view));
    OK(eoc_worker_view_release(worker, document, view));
    CHECK(eoc_worker_view_release(worker, document, view) == EOC_INVALID_HANDLE);
    OK(eoc_worker_discard_document(worker, document));
    OK(eoc_worker_close(worker));
    OK(eoc_engine_close(engine));
}

static eoc_task_info task_end(eoc_task task, eoc_status expected) {
    eoc_task_info info;
    INIT(info);
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    OK(eoc_task_info_get(task, &info));
    CHECK(info.state == EOC_TASK_FINISHED && info.status == expected);
    return info;
}

/* Opening and saving as tasks. A document that nobody takes is closed, and one in use is not. */
static void worker_tasks(const char *program, const char *file) {
    eoc_engine engine = engine_new(1);
    eoc_worker worker = worker_new(engine, program, file, "tasks", EOC_APP_DOC);
    eoc_worker_file_options options;
    eoc_worker_document_info info;
    eoc_task_info ended;
    eoc_task task = 0, second = 0;
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    eoc_error error;
    char path[1024];
    uint64_t document = 0, same_document = 0, other = 0, revision;
    size_t length = 0;

    CHECK(snprintf(path, sizeof(path), "%s.task.docx", file) < (int)sizeof(path));
    remove(path);
    INIT(options);
    options.path = path;
    options.path_length = strlen(path);
    OK(eoc_worker_open_file_async(worker, &options, &task));
    ended = task_end(task, EOC_IO_ERROR);
    CHECK(ended.kind == EOC_TASK_OPEN && eoc_task_take(task, &document) == EOC_IO_ERROR && document == 0);
    OK(eoc_task_release(task));
    free(make_file(engine, path, &length));

    /* Two results name one document. It stays open until both are given up. */
    OK(eoc_worker_open_file_async(worker, &options, &task));
    OK(eoc_worker_open_file_async(worker, &options, &second));
    CHECK(task_end(task, EOC_OK).result == EOC_RESULT_WORKER_DOCUMENT);
    task_end(second, EOC_OK);
    OK(eoc_task_release(second));
    OK(eoc_task_take(task, &document));
    OK(eoc_task_release(task));
    info = info_in(worker, document);
    CHECK(info.has_file && !info.modified);
    OK(eoc_worker_close_document(worker, document));
    OK(eoc_worker_open_file_async(worker, &options, &task));
    task_end(task, EOC_OK);
    OK(eoc_task_release(task));
    INIT(info);
    CHECK(eoc_worker_document_info_get(worker, document + 1, &info) == EOC_INVALID_HANDLE);

    /* A second opening of a document in use gives its number and never closes it. */
    OK(open_in(worker, path, NULL, &document));
    OK(eoc_worker_open_file_async(worker, &options, &task));
    task_end(task, EOC_OK);
    OK(eoc_task_release(task));
    OK(eoc_worker_open_file_async(worker, &options, &task));
    task_end(task, EOC_OK);
    OK(eoc_task_take(task, &same_document));
    OK(eoc_task_release(task));
    CHECK(same_document == document);

    revision = add_in(worker, document, info_in(worker, document).revision.revision, "in the background");
    OK(eoc_worker_save_async(worker, document, &task));
    ended = task_end(task, EOC_OK);
    CHECK(ended.kind == EOC_TASK_SAVE && ended.result == EOC_RESULT_REVISION && ended.revision.revision == revision);
    OK(eoc_task_release(task));
    info = info_in(worker, document);
    CHECK(!info.modified && info.saved_revision == revision);
    OK(eoc_worker_save_as_async(worker, document, file, strlen(file), 0, &task));
    task_end(task, EOC_CONFLICT);
    INIT(error);
    OK(eoc_task_error(task, &error));
    CHECK(key_is(&error, "target.exists"));
    OK(eoc_task_release(task));
    CHECK(eoc_worker_save_as_async(worker, document, file, strlen(file), 2, &task) == EOC_INVALID_ARGUMENT);

    OK(eoc_worker_encode_async(worker, document, &info.revision, &task));
    CHECK(task_end(task, EOC_OK).result == EOC_RESULT_BUFFER);
    OK(eoc_task_take(task, &buffer));
    OK(eoc_task_release(task));
    OK(eoc_buffer_data(buffer, &bytes));
    OK(eoc_worker_open_bytes_async(worker, bytes.data, bytes.length, NULL, 0, &task));
    OK(eoc_buffer_release(buffer));
    task_end(task, EOC_OK);
    OK(eoc_task_take(task, &other));
    OK(eoc_task_release(task));
    CHECK(other != document && info_in(worker, other).object_count == info.object_count);
    OK(eoc_worker_close(worker));
    OK(eoc_engine_close(engine));
}

static eoc_clip_part clip_part(eoc_worker worker, uint64_t document, uint64_t clip, uint32_t format) {
    eoc_clip_part part;
    INIT(part);
    OK(eoc_worker_clip_get(worker, document, clip, format, 0, &part));
    return part;
}

static eoc_find_options find_options(eoc_revision revision, const char *pattern, const char *replacement) {
    eoc_find_options options;
    INIT(options);
    options.expected = revision;
    options.pattern.data = pattern;
    options.pattern.length = strlen(pattern);
    options.replacement.data = replacement;
    options.replacement.length = strlen(replacement);
    return options;
}

/* Copying, cutting in two steps, searching and composing, as the menus and the input method of a program do it. */
static void worker_input(const char *program, const char *file) {
    eoc_engine engine = engine_new(1);
    eoc_worker worker = worker_new(engine, program, file, "input", EOC_APP_DOC);
    eoc_revision revision, before, other_revision;
    eoc_edit edit;
    eoc_target target;
    eoc_worker_clip clip, held;
    eoc_clip_part part;
    eoc_clip_source source;
    eoc_worker_pasted pasted;
    eoc_view_info view_info;
    eoc_find_options options;
    eoc_selection selection;
    eoc_task task = 0;
    eoc_handle found = 0;
    eoc_bytes bytes;
    uint64_t document = 0, other = 0, view = 0, other_view = 0, object = 0, count = 0, composition = 0, offset = 0;
    uint32_t state = 0, reason = 0;

    OK(eoc_worker_open(worker, &document));
    OK(eoc_worker_open(worker, &other));
    revision = info_in(worker, document).revision;
    edit = paragraph_edit(EOC_EDIT_INSERT_PARAGRAPH, 0, "alpha beta alpha");
    OK(eoc_worker_edit(worker, document, &revision, &edit, 1, &object, &revision));
    target = object_target(object);
    OK(eoc_worker_view_attach(worker, document, 9525u * 400u, 9525u * 300u, &view));
    OK(eoc_worker_view_attach(worker, other, 9525u * 400u, 9525u * 300u, &other_view));
    OK(eoc_worker_view_action(worker, document, view, &revision, EOC_ACTION_COPY, &state, &reason));
    CHECK(state == EOC_ACTION_DISABLED && reason != EOC_REASON_NONE);

    OK(eoc_worker_view_select_text(worker, document, view, &revision, &target, 6, EOC_SELECT_REPLACE));
    OK(eoc_worker_view_move_caret(worker, document, view, &revision, EOC_MOVE_END, 1));
    OK(eoc_worker_view_action(worker, document, view, &revision, EOC_ACTION_COPY, &state, &reason));
    CHECK(state == EOC_ACTION_AVAILABLE && reason == EOC_REASON_NONE);
    INIT(clip);
    OK(eoc_worker_view_copy(worker, document, view, &revision, 1, &clip));
    CHECK(clip.clip != 0 && clip.pictures == 0 && !clip.confidential);
    CHECK(reads(worker, document, revision, target, "alpha beta alpha"));
    part = clip_part(worker, document, clip.clip, EOC_CLIP_TEXT);
    OK(eoc_buffer_data(part.data, &bytes));
    CHECK(bytes.length == 10 && memcmp(bytes.data, "beta alpha", 10) == 0);
    OK(eoc_buffer_release(part.data));
    part = clip_part(worker, document, clip.clip, EOC_CLIP_HTML);
    OK(eoc_buffer_data(part.data, &bytes));
    CHECK(part.start < part.end && part.end <= bytes.length);
    INIT(source);
    source.format = EOC_CLIP_HTML;
    source.data = bytes.data;
    source.length = bytes.length;
    source.start = part.start;
    source.end = part.end;
    source.locale = "en-US";
    source.locale_length = 5;
    source.year = 2027;
    INIT(held);
    OK(eoc_worker_hold_clip(worker, other, &source, &held));
    CHECK(held.clip != 0);
    OK(eoc_buffer_release(part.data));
    part = clip_part(worker, document, clip.clip, EOC_CLIP_RTF);
    OK(eoc_buffer_data(part.data, &bytes));
    CHECK(bytes.length > 5 && memcmp(bytes.data, "{\\rtf", 5) == 0);
    OK(eoc_buffer_release(part.data));

    /* Another document takes the package, also after the cut is finished. */
    part = clip_part(worker, document, clip.clip, EOC_CLIP_PACKAGE);
    before = revision;
    OK(eoc_worker_finish_cut(worker, document, clip.clip, &revision, &revision));
    CHECK(reads(worker, document, revision, target, "alpha "));
    CHECK(eoc_worker_finish_cut(worker, document, clip.clip, &before, &revision) != EOC_OK);
    OK(eoc_buffer_data(part.data, &bytes));
    INIT(source);
    source.format = EOC_CLIP_PACKAGE;
    source.data = bytes.data;
    source.length = bytes.length;
    INIT(held);
    OK(eoc_worker_hold_clip(worker, other, &source, &held));
    OK(eoc_buffer_release(part.data));
    other_revision = info_in(worker, other).revision;
    {
        eoc_object_info first;
        INIT(first);
        OK(eoc_worker_object(worker, other, &other_revision, 0, &first));
        target = object_target(first.object);
    }
    OK(eoc_worker_view_select_text(worker, other, other_view, &other_revision, &target, 0, EOC_SELECT_REPLACE));
    INIT(pasted);
    CHECK(eoc_worker_view_paste_clip(worker, other, other_view, &other_revision, held.clip + 1, &pasted) != EOC_OK);
    OK(eoc_worker_view_paste_clip(worker, other, other_view, &other_revision, held.clip, &pasted));
    CHECK(pasted.left_out == 0 && reads(worker, other, pasted.revision, target, "beta alpha"));
    other_revision = pasted.revision;

    /* Searching and replacing as tasks. */
    options = find_options(other_revision, "A", "");
    OK(eoc_worker_find_async(worker, other, &options, &task));
    CHECK(task_end(task, EOC_OK).result == EOC_RESULT_MATCHES);
    OK(eoc_task_take(task, &found));
    OK(eoc_task_release(task));
    INIT(selection);
    OK(eoc_matches_get(found, 1, &selection, &count));
    CHECK(count == 3 && selection.target.object == target.object && selection.anchor == 5 && selection.focus == 6);
    CHECK(eoc_matches_get(found, 3, &selection, &count) == EOC_INVALID_ARGUMENT && count == 3);
    OK(eoc_matches_release(found));
    options = find_options(other_revision, "(", "");
    options.flags = EOC_FIND_REGEX;
    CHECK(eoc_worker_find_async(worker, other, &options, &task) == EOC_INVALID_ARGUMENT);
    options = find_options(other_revision, "(al)pha", "${1}so");
    options.flags = EOC_FIND_REGEX;
    OK(eoc_worker_replace_async(worker, other, &options, &task));
    {
        eoc_task_info ended = task_end(task, EOC_OK);
        CHECK(ended.replaced == 1 && ended.result == EOC_RESULT_REVISION);
        other_revision = ended.revision;
    }
    OK(eoc_task_release(task));
    CHECK(reads(worker, other, other_revision, target, "beta also"));

    /* An input method composes only in a focused view, and the document changes with the commit. */
    OK(eoc_worker_view_select_text(worker, other, other_view, &other_revision, &target, 4, EOC_SELECT_REPLACE));
    CHECK(eoc_worker_view_begin_composition(worker, other, other_view, &other_revision, &composition) != EOC_OK);
    OK(eoc_worker_view_set_focus(worker, other, other_view, 1));
    OK(eoc_worker_view_begin_composition(worker, other, other_view, &other_revision, &composition));
    OK(eoc_worker_view_update_composition(worker, other, other_view, composition, "ni", 2, 2));
    OK(eoc_worker_view_composition_anchor(worker, other, other_view, composition, &target, &offset));
    CHECK(offset == 4);
    INIT(view_info);
    OK(eoc_worker_view_info_get(worker, other, other_view, &view_info));
    CHECK(view_info.composition == composition && view_info.focused == 1 && view_info.ranges == 1);
    CHECK(reads(worker, other, other_revision, target, "beta also"));
    OK(eoc_worker_view_commit_composition(worker, other, other_view, composition, "\xe4\xbd\xa0", 3, &other_revision));
    CHECK(reads(worker, other, other_revision, target, "beta\xe4\xbd\xa0 also"));
    CHECK(eoc_worker_view_cancel_composition(worker, other, other_view, composition) != EOC_OK);
    OK(eoc_worker_discard_document(worker, document));
    OK(eoc_worker_discard_document(worker, other));
    OK(eoc_worker_close(worker));
    OK(eoc_engine_close(engine));
}

static int cell_reads(eoc_worker worker, uint64_t document, eoc_revision revision, eoc_edit at, uint32_t state, uint32_t kind, double number, const char *text) {
    eoc_cell_result result;
    eoc_buffer buffer = 0;
    int equal;
    INIT(result);
    OK(eoc_worker_cell(worker, document, &revision, &at.target, &result, &buffer));
    equal = result.state == state && result.value_kind == kind && result.number == number && text_is(result.text, text);
    OK(eoc_buffer_release(buffer));
    return equal;
}

/* A workbook in a worker: cells, a calculation that can be cancelled, and its sheets. */
static void worker_sheet(const char *program, const char *file) {
    eoc_engine engine = engine_new(2);
    eoc_worker worker = worker_new(engine, program, file, "sheet", EOC_APP_TABLE);
    eoc_object_info object;
    eoc_recalculate_options options;
    eoc_revision revision;
    eoc_edit edits[4];
    eoc_task task = 0;
    eoc_task_info info;
    eoc_error error;
    uint64_t document = 0, view = 0, count = 0;

    OK(eoc_worker_open(worker, &document));
    revision = info_in(worker, document).revision;
    INIT(object);
    OK(eoc_worker_object(worker, document, &revision, 0, &object));
    CHECK(object.kind == EOC_OBJECT_TABLE && object.rows > 0 && object.columns > 0);
    edits[0] = cell(object.object, 0, 0, EOC_VALUE_NUMBER, NULL, 21);
    edits[1] = cell(object.object, 0, 1, EOC_VALUE_FORMULA, "=A1*2", 0);
    edits[2] = cell(object.object, 0, 2, EOC_VALUE_FORMULA, "=\"n\"&B1", 0);
    edits[3] = cell(object.object, 0, 3, EOC_VALUE_BOOLEAN, NULL, 1);
    OK(eoc_worker_edit(worker, document, &revision, edits, 4, NULL, &revision));
    CHECK(reads(worker, document, revision, edits[1].target, "=A1*2"));

    INIT(options);
    options.expected = revision;
    options.now = 45000;
    options.cell_limit = 10000;
    CHECK(eoc_worker_recalculate_async(worker, document, &options, &task) == EOC_INVALID_ARGUMENT);
    options.cell_limit = 0;
    OK(eoc_worker_recalculate_async(worker, document, &options, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(info);
    OK(eoc_task_info_get(task, &info));
    CHECK(info.status == EOC_OK && info.result == EOC_RESULT_REVISION && info.failed_cells == 0);
    CHECK(info.revision.calculation > revision.calculation && same(info.revision, info_in(worker, document).revision));
    OK(eoc_task_release(task));
    CHECK(cell_reads(worker, document, info.revision, edits[0], EOC_CELL_INPUT, EOC_VALUE_NUMBER, 21, ""));
    CHECK(cell_reads(worker, document, info.revision, edits[1], EOC_CELL_CALCULATED, EOC_VALUE_NUMBER, 42, ""));
    CHECK(cell_reads(worker, document, info.revision, edits[2], EOC_CELL_CALCULATED, EOC_VALUE_TEXT, 0, "n42"));
    CHECK(cell_reads(worker, document, info.revision, edits[3], EOC_CELL_INPUT, EOC_VALUE_BOOLEAN, 1, ""));
    edits[3].target.column = 4;
    CHECK(cell_reads(worker, document, info.revision, edits[3], EOC_CELL_INPUT, EOC_VALUE_BLANK, 0, ""));

    /* The expected revision is no longer current. */
    OK(eoc_worker_recalculate_async(worker, document, &options, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(error);
    OK(eoc_task_error(task, &error));
    CHECK(error.status == EOC_STALE_REVISION && error.commit == EOC_COMMIT_NONE);
    OK(eoc_task_release(task));

    OK(eoc_worker_set_chart_word(worker, document, EOC_CHART_WORD_TOTAL, "Total", 5));
    CHECK(eoc_worker_set_chart_word(worker, document, 9, "Total", 5) == EOC_INVALID_ARGUMENT);
    OK(eoc_worker_view_attach(worker, document, 9525u * 400u, 9525u * 300u, &view));
    OK(eoc_worker_view_select(worker, document, view, &info.revision, &edits[0].target, EOC_SELECT_REPLACE));
    OK(eoc_worker_view_show(worker, document, view, 0, &count));
    CHECK(count > 0);
    CHECK(eoc_worker_view_show(worker, document, view, count, &count) == EOC_INVALID_ARGUMENT && count > 0);
    OK(eoc_worker_discard_document(worker, document));
    CHECK(eoc_worker_view_show(worker, document, view, 0, &count) == EOC_INVALID_HANDLE);
    OK(eoc_worker_close(worker));
    OK(eoc_engine_close(engine));
}

#define STEP(call) (printf("%s\n", #call), fflush(stdout), call)

int main(int count, char **arguments) {
    CHECK(count == 6);
    STEP(versions());
    STEP(sizes());
    STEP(handles(arguments[2]));
    STEP(documents());
    STEP(calculation());
    STEP(views());
    STEP(callbacks());
    STEP(cancelling());
    STEP(quotas());
    STEP(files(arguments[4]));
    STEP(objects(arguments[5]));
    STEP(credentials(arguments[3]));
    STEP(workers(arguments[1], arguments[4]));
    STEP(worker_files(arguments[1], arguments[3], arguments[4]));
    STEP(worker_text(arguments[1], arguments[3], arguments[4], arguments[5]));
    STEP(worker_tasks(arguments[1], arguments[4]));
    STEP(worker_input(arguments[1], arguments[4]));
    STEP(worker_sheet(arguments[1], arguments[4]));
    puts("done");
    return 0;
}
