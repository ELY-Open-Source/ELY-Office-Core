/* Built against the header of ABI 1.0 and linked with the current library. */
#include "support.h"

#if EOC_ABI_VERSION != 0x00010000u
#error this client needs the 1.0 header
#endif

typedef struct { counter events; counter released; eoc_revision current; } seen;

static eoc_status EOC_CALL on_event(void *context, const eoc_event *event) {
    seen *s = (seen *)context;
    CHECK(event->size >= sizeof(*event) && event->kind == EOC_EVENT_DOCUMENT_CHANGED);
    s->current = event->current;
    ADD(s->events);
    return EOC_OK;
}

static void EOC_CALL on_release(void *context) { ADD(((seen *)context)->released); }

#define GUARDED(type) struct { type value; uint64_t after[4]; }
#define ARM(item) \
    (memset(&(item), 0xAB, sizeof(item)), (item).value.size = (uint32_t)sizeof((item).value), \
     (item).value.version = EOC_STRUCT_VERSION)

static int intact(const uint64_t *after) {
    const uint64_t mark = 0xABABABABABABABABu;
    return after[0] == mark && after[1] == mark && after[2] == mark && after[3] == mark;
}

int main(void) {
    GUARDED(eoc_version_info) version;
    GUARDED(eoc_engine_info) info;
    GUARDED(eoc_error) error;
    GUARDED(eoc_task_info) task_info;
    eoc_engine_options options;
    eoc_subscription_options subscription;
    eoc_engine engine = 0;
    eoc_subscription handle = 0;
    eoc_document document = 0;
    eoc_revision revision, stale;
    eoc_snapshot snapshot = 0;
    eoc_task task = 0;
    eoc_buffer buffer = 0;
    eoc_bytes bytes;
    seen s;

    CHECK(eoc_abi_version() >> 16 == EOC_ABI_VERSION >> 16 && eoc_abi_version() > EOC_ABI_VERSION);
    ARM(version);
    OK(eoc_version(&version.value));
    CHECK(version.value.size == sizeof(version.value) && intact(version.after));
    INIT(options);
    options.max_pending_tasks = 5;
    OK(eoc_engine_create(EOC_ABI_VERSION, &options, &engine));
    ARM(info);
    OK(eoc_engine_info_get(engine, &info.value));
    CHECK(info.value.max_pending_tasks == 5 && info.value.task_threads == 1 && intact(info.after));

    memset(&s, 0, sizeof(s));
    INIT(subscription);
    subscription.events = EOC_EVENT_DOCUMENT_CHANGED;
    subscription.callback = on_event;
    subscription.release = on_release;
    subscription.context = &s;
    OK(eoc_engine_subscribe(engine, &subscription, &handle));
    OK(eoc_document_create(engine, EOC_FORMAT_ODT, EOC_VARIANT_ODF_1_3, &document));
    stale = revision = current(document);
    insert(document, "old client", &revision);
    UNTIL(READ(s.events) == 1);
    CHECK(same(s.current, revision));
    CHECK(eoc_document_undo(document, &stale, &stale) == EOC_STALE_REVISION);
    ARM(error);
    OK(eoc_last_error(&error.value));
    CHECK(key_is(&error.value, "model.stale_revision") && intact(error.after));

    OK(eoc_document_snapshot(document, &snapshot));
    OK(eoc_document_save_async(document, snapshot, EOC_SAVE_NEW_FILE, &task));
    OK(eoc_task_wait(task, EOC_WAIT_FOREVER));
    ARM(task_info);
    OK(eoc_task_info_get(task, &task_info.value));
    CHECK(task_info.value.result == EOC_RESULT_BUFFER && intact(task_info.after));
    OK(eoc_task_take(task, &buffer));
    OK(eoc_engine_close(engine));
    CHECK(READ(s.released) == 1);
    OK(eoc_buffer_data(buffer, &bytes));
    CHECK(bytes.length > 100);
    OK(eoc_buffer_release(buffer));
    puts("done");
    return 0;
}
