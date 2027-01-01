/* SPDX-License-Identifier: MIT */
/*
 * Opens a text document, replaces text, types at a caret, undoes the typing and saves a copy.
 *
 * Usage: document INPUT OUTPUT
 */
#include "example.h"

static eoc_status EOC_CALL on_change(void *context, const eoc_event *event) {
    /* Runs on the event thread of the engine. The event is borrowed until this returns. */
    eoc_revision *last = (eoc_revision *)context;
    *last = event->current;
    return EOC_OK;
}

int main(int count, char **arguments) {
    eoc_engine_options limits;
    eoc_subscription_options events;
    eoc_subscription subscription = 0;
    eoc_engine engine = 0;
    eoc_document document;
    eoc_snapshot snapshot = 0;
    eoc_view view = 0;
    eoc_revision opened, revision, seen;
    eoc_edit edit;
    eoc_target target;
    uint64_t offset;
    if (count != 3) fail("document INPUT OUTPUT");

    INIT(limits);
    limits.max_input_bytes = 64u << 20; /* 0 keeps a default. */
    CALL(eoc_engine_create(EOC_ABI_VERSION, &limits, &engine));
    memset(&seen, 0, sizeof(seen));
    INIT(events);
    events.events = EOC_EVENT_DOCUMENT_CHANGED;
    events.callback = on_change;
    events.context = &seen;
    CALL(eoc_engine_subscribe(engine, &events, &subscription));
    document = open_file(engine, arguments[1]);

    /* An edit names the revision it starts from and is one undo step. */
    CALL(eoc_document_snapshot(document, &snapshot));
    target = find_text(snapshot, "R-17", &offset);
    CALL(eoc_snapshot_release(snapshot));
    edit = replace(target, offset, "R-17", "R-18");
    opened = revision = current(document);
    CALL(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision));
    if (eoc_document_edit(document, &opened, &edit, 1, NULL, &opened) != EOC_STALE_REVISION) fail("stale");

    CALL(eoc_view_attach(document, 7560000, 10692000, &view));
    CALL(eoc_view_select_text(view, &revision, &target, offset + 4, EOC_SELECT_REPLACE));
    CALL(eoc_view_type_text(view, &revision, " typed", 6, &revision));
    CALL(eoc_document_undo(document, &revision, &revision));
    CALL(eoc_view_release(view));

    save_copy(document, arguments[2]);
    CALL(eoc_document_close(document));
    /* Delivers the events still waiting, then ends the subscription. eoc_unsubscribe would drop them. */
    CALL(eoc_engine_close(engine));
    printf("changed %d\n", seen.revision > 0);
    return 0;
}
