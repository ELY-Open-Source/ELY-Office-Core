// A callback that throws. Without arguments it is guarded, with one the exception leaves it.
#include "support.h"

#include <stdexcept>

static counter thrown, released;

static eoc_status failing(void *, const eoc_event *) {
    ADD(thrown);
    throw std::runtime_error("from the callback");
}

static eoc_status EOC_CALL escaping(void *, const eoc_event *) {
    puts("throwing");
    fflush(stdout);
    throw std::runtime_error("from the callback");
}

static void EOC_CALL on_release(void *) noexcept { ADD(released); }

int main(int count, char **) {
    eoc_engine engine = 0;
    eoc_document document = 0;
    eoc_subscription subscription = 0;
    eoc_subscription_options options;
    eoc_engine_info info;
#if defined(_WIN32)
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    _set_abort_behavior(0, _WRITE_ABORT_MSG | _CALL_REPORTFAULT);
#endif
    OK(eoc_engine_create(EOC_ABI_VERSION, nullptr, &engine));
    OK(eoc_document_create(engine, EOC_FORMAT_DOCX, EOC_VARIANT_DEFAULT, &document));
    INIT(options);
    options.events = EOC_EVENT_DOCUMENT_CHANGED;
    options.callback = count > 1 ? reinterpret_cast<eoc_event_fn>(escaping) : eoc::guarded<failing>;
    options.release = on_release;
    OK(eoc_engine_subscribe(engine, &options, &subscription));
    eoc_revision revision = current(document);
    insert(document, "one", &revision);
    UNTIL(READ(released) == 1);
    insert(document, "two", &revision);
    INIT(info);
    OK(eoc_engine_info_get(engine, &info));
    CHECK(info.failed_callbacks == 1 && info.subscriptions == 0);
    OK(eoc_engine_close(engine));
    CHECK(READ(thrown) == 1 && READ(released) == 1);
    puts("done");
    return 0;
}
