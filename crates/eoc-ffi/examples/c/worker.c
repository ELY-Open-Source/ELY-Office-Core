/* SPDX-License-Identifier: MIT */
/*
 * Runs a document in a separate process, so a crash there does not end this one.
 *
 * Usage: worker PROGRAM
 */
#include "example.h"

int main(int count, char **arguments) {
    eoc_engine engine = 0;
    eoc_worker worker = 0;
    eoc_worker_options options;
    eoc_worker_state state;
    eoc_status status;
    uint64_t document = 0;
    if (count != 2) fail("worker PROGRAM");

    CALL(eoc_engine_create(EOC_ABI_VERSION, NULL, &engine));
    INIT(options);
    options.program = arguments[1]; /* eoc-worker of the same build. Another one is refused. */
    options.program_length = strlen(arguments[1]);
    options.app = EOC_APP_DOC;
    CALL(eoc_worker_start(engine, &options, &worker));
    CALL(eoc_worker_open(worker, &document));
    INIT(state);
    status = eoc_worker_execute(worker, document, 0, EOC_WORKER_INSERT_ATOM, "first", 5, &state);
    if (status == EOC_COMMIT_UNKNOWN) {
        /* The process ended before it answered. Nothing is repeated: read back what survived. */
        INIT(state);
        CALL(eoc_worker_recover(worker, &state));
    } else if (status != EOC_OK) {
        fail("insert");
    }
    printf("atoms %u %.*s\n", (unsigned)state.atom_count, (int)state.text_length, state.text);
    CALL(eoc_worker_close_document(worker, document));
    CALL(eoc_worker_close(worker));
    CALL(eoc_engine_close(engine));
    return 0;
}
