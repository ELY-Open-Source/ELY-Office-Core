/* SPDX-License-Identifier: MIT */
/*
 * Opens a workbook on a task thread, changes a cell, recalculates, reads the result and saves a copy.
 *
 * Usage: workbook INPUT OUTPUT
 */
#include "example.h"

/* Wait for a task. A window would poll with 0 or subscribe to EOC_EVENT_TASK_FINISHED instead. */
static void finish(eoc_task task) {
    eoc_error error;
    CALL(eoc_task_wait(task, EOC_WAIT_FOREVER));
    INIT(error);
    CALL(eoc_task_error(task, &error));
    if (error.status != EOC_OK) {
        fprintf(stderr, "%d %.*s\n", (int)error.status, (int)error.key_length, error.key);
        exit(1);
    }
}

int main(int count, char **arguments) {
    eoc_engine engine = 0;
    eoc_open_options source;
    eoc_document document = 0;
    eoc_task task = 0;
    eoc_snapshot snapshot = 0;
    eoc_object_info sheet;
    eoc_edit edit;
    eoc_recalculate_options options;
    eoc_cell_result result;
    eoc_text formula;
    eoc_revision revision;
    uint8_t *data;
    if (count != 3) fail("workbook INPUT OUTPUT");

    CALL(eoc_engine_create(EOC_ABI_VERSION, NULL, &engine));
    INIT(source);
    source.data = data = read_file(arguments[1], &source.length);
    CALL(eoc_document_open_async(engine, &source, &task));
    free(data); /* The task has its own copy. eoc_task_cancel would stop it. */
    finish(task);
    CALL(eoc_task_take(task, &document));
    CALL(eoc_task_release(task));

    CALL(eoc_document_snapshot(document, &snapshot));
    INIT(sheet);
    CALL(eoc_snapshot_object(snapshot, 0, &sheet));
    CALL(eoc_snapshot_release(snapshot));
    if (sheet.kind != EOC_OBJECT_TABLE) fail("table");

    /* Rows and columns start at zero: B2 is row 1, column 1. */
    INIT(edit);
    edit.kind = EOC_EDIT_SET_CELL;
    edit.target.object = sheet.object;
    edit.target.kind = EOC_TARGET_CELL;
    edit.target.row = 1;
    edit.target.column = 1;
    edit.value_kind = EOC_VALUE_NUMBER;
    edit.number = 25;
    revision = current(document);
    CALL(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision));

    /* Time and seed are inputs, so the same workbook gives the same result again. */
    INIT(options);
    options.expected = revision;
    options.now = 46024;
    options.seed = 1;
    options.cell_limit = 1u << 24;
    options.command = EOC_RECALCULATE_CHANGED;
    CALL(eoc_document_recalculate_async(document, &options, &task));
    finish(task);
    CALL(eoc_task_release(task));

    CALL(eoc_document_snapshot(document, &snapshot));
    edit.target.column = 2;
    INIT(result);
    CALL(eoc_snapshot_cell(snapshot, &edit.target, &result));
    if (result.state != EOC_CELL_CALCULATED || result.value_kind != EOC_VALUE_NUMBER) fail("C2");
    CALL(eoc_snapshot_text(snapshot, &edit.target, &formula));
    printf("C2 %.*s %g\n", (int)formula.length, formula.data, result.number);
    CALL(eoc_snapshot_release(snapshot));

    save_copy(document, arguments[2]);
    CALL(eoc_engine_close(engine)); /* Releases the document too. */
    return 0;
}
