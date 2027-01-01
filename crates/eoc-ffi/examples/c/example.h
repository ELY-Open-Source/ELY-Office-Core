/* SPDX-License-Identifier: MIT */
/* Shared by the examples: failed calls, files and the setup of sized structs. */
#ifndef EXAMPLE_H
#define EXAMPLE_H

#ifdef _MSC_VER
#define _CRT_SECURE_NO_WARNINGS
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "eoc.h"

/* Every sized struct needs its size and version before a call, for outputs too. */
#define INIT(value) \
    (memset(&(value), 0, sizeof(value)), (value).size = (uint32_t)sizeof(value), (value).version = EOC_STRUCT_VERSION)

/* The error record belongs to this thread and holds a stable key, not a text for users. */
#define CALL(call) \
    do { \
        eoc_status status_ = (call); \
        if (status_ != EOC_OK) { \
            eoc_error error_; \
            INIT(error_); \
            eoc_last_error(&error_); \
            fprintf(stderr, "%s: %d %.*s\n", #call, (int)status_, (int)error_.key_length, error_.key); \
            exit(1); \
        } \
    } while (0)

static inline void fail(const char *what) {
    fprintf(stderr, "%s\n", what);
    exit(1);
}

static inline uint8_t *read_file(const char *path, uint64_t *length) {
    FILE *file = fopen(path, "rb");
    long size = -1;
    uint8_t *data;
    if (!file || fseek(file, 0, SEEK_END) != 0 || (size = ftell(file)) < 0 || fseek(file, 0, SEEK_SET) != 0) fail(path);
    data = (uint8_t *)malloc((size_t)size + 1);
    if (!data || fread(data, 1, (size_t)size, file) != (size_t)size) fail(path);
    fclose(file);
    *length = (uint64_t)size;
    return data;
}

/* Refuses to replace a file. The library lends the bytes until the buffer is released. */
static inline void write_buffer(const char *path, eoc_buffer buffer) {
    eoc_bytes bytes;
    FILE *file = fopen(path, "wbx");
    CALL(eoc_buffer_data(buffer, &bytes));
    if (!file || fwrite(bytes.data, 1, (size_t)bytes.length, file) != bytes.length || fclose(file) != 0) fail(path);
    CALL(eoc_buffer_release(buffer));
}

static inline eoc_document open_file(eoc_engine engine, const char *path) {
    eoc_open_options options;
    eoc_document document = 0;
    uint8_t *data;
    INIT(options);
    options.data = data = read_file(path, &options.length);
    CALL(eoc_document_open(engine, &options, &document));
    free(data); /* Inputs are only borrowed for the call. */
    return document;
}

static inline eoc_revision current(eoc_document document) {
    eoc_document_info info;
    INIT(info);
    CALL(eoc_document_info_get(document, &info));
    return info.revision;
}

/* Save a copy. The save point moves only after the caller has written the file. */
static inline void save_copy(eoc_document document, const char *path) {
    eoc_snapshot snapshot = 0;
    eoc_buffer buffer = 0;
    CALL(eoc_document_snapshot(document, &snapshot));
    CALL(eoc_document_save(document, snapshot, EOC_SAVE_NEW_FILE, &buffer));
    write_buffer(path, buffer);
    CALL(eoc_document_mark_saved(document, snapshot));
    CALL(eoc_snapshot_release(snapshot));
}

/* Find the first paragraph or text box that holds text. offset counts UTF-8 bytes. */
static inline eoc_target find_text(eoc_snapshot snapshot, const char *text, uint64_t *offset) {
    eoc_snapshot_info info;
    uint64_t index, at, length = strlen(text);
    INIT(info);
    CALL(eoc_snapshot_info_get(snapshot, &info));
    for (index = 0; index < info.object_count; index++) {
        eoc_object_info object;
        eoc_target target;
        eoc_text found;
        INIT(object);
        CALL(eoc_snapshot_object(snapshot, index, &object));
        memset(&target, 0, sizeof(target));
        target.object = object.object;
        if (object.kind != EOC_OBJECT_PARAGRAPH && object.kind != EOC_OBJECT_DRAWING) continue;
        if (eoc_snapshot_text(snapshot, &target, &found) != EOC_OK) continue; /* A drawing without text. */
        for (at = 0; at + length <= found.length; at++) {
            if (memcmp(found.data + at, text, (size_t)length) == 0) {
                *offset = at;
                return target;
            }
        }
    }
    fail(text);
    return (eoc_target){0, 0, 0, 0, 0};
}

static inline eoc_edit replace(eoc_target target, uint64_t start, const char *old_text, const char *new_text) {
    eoc_edit edit;
    INIT(edit);
    edit.kind = EOC_EDIT_REPLACE_TEXT;
    edit.target = target;
    edit.start = start;
    edit.end = start + strlen(old_text);
    edit.text = new_text;
    edit.text_length = strlen(new_text);
    return edit;
}

#endif
