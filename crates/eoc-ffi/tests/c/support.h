/* Checks, threads and files for the test clients. */
#ifndef SUPPORT_H
#define SUPPORT_H

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#define _CRT_SECURE_NO_WARNINGS
#include <windows.h>
#include <io.h>
#include <tlhelp32.h>
#else
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <unistd.h>
#endif
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "eoc.h"

#define INIT(value) \
    (memset(&(value), 0, sizeof(value)), (value).size = (uint32_t)sizeof(value), (value).version = EOC_STRUCT_VERSION)

static inline void explain(int line, const char *text) {
    eoc_error error;
    INIT(error);
    eoc_last_error(&error);
    printf("line %d: %s\nlast error %d %.*s edit %u\n", line, text, (int)error.status, (int)error.key_length,
           error.key, error.edit_index);
    fflush(stdout);
    exit(1);
}

#define CHECK(test) ((test) ? (void)0 : explain(__LINE__, #test))
#define OK(call) CHECK((call) == EOC_OK)

#if defined(_WIN32)
typedef HANDLE thread_id;
typedef struct { void (*body)(void *); void *context; } thread_start;
static inline DWORD WINAPI thread_main(LPVOID raw) {
    thread_start start = *(thread_start *)raw;
    free(raw);
    start.body(start.context);
    return 0;
}
static inline thread_id thread_run(void (*body)(void *), void *context) {
    thread_start *start = (thread_start *)malloc(sizeof(*start));
    thread_id thread;
    CHECK(start != NULL);
    start->body = body;
    start->context = context;
    thread = CreateThread(NULL, 0, thread_main, start, 0, NULL);
    CHECK(thread != NULL);
    return thread;
}
static inline void thread_join(thread_id thread) {
    CHECK(WaitForSingleObject(thread, 60000) == WAIT_OBJECT_0);
    CloseHandle(thread);
}
static inline unsigned long thread_self(void) { return GetCurrentThreadId(); }
static inline void pause_ms(unsigned time) { Sleep(time); }
typedef volatile LONG counter;
#define ADD(value) InterlockedIncrement(&(value))
#define READ(value) InterlockedCompareExchange(&(value), 0, 0)
static inline void *library_symbol(const char *path, const char *name) {
    HMODULE module = LoadLibraryA(path);
    CHECK(module != NULL);
    return (void *)(uintptr_t)GetProcAddress(module, name);
}
#else
typedef pthread_t thread_id;
typedef struct { void (*body)(void *); void *context; } thread_start;
static inline void *thread_main(void *raw) {
    thread_start start = *(thread_start *)raw;
    free(raw);
    start.body(start.context);
    return NULL;
}
static inline thread_id thread_run(void (*body)(void *), void *context) {
    thread_start *start = (thread_start *)malloc(sizeof(*start));
    thread_id thread;
    CHECK(start != NULL);
    start->body = body;
    start->context = context;
    CHECK(pthread_create(&thread, NULL, thread_main, start) == 0);
    return thread;
}
static inline void thread_join(thread_id thread) { CHECK(pthread_join(thread, NULL) == 0); }
static inline unsigned long thread_self(void) { return (unsigned long)pthread_self(); }
static inline void pause_ms(unsigned time) { usleep(time * 1000); }
typedef volatile long counter;
#define ADD(value) __atomic_add_fetch(&(value), 1, __ATOMIC_SEQ_CST)
#define READ(value) __atomic_load_n(&(value), __ATOMIC_SEQ_CST)
static inline void *library_symbol(const char *path, const char *name) {
    void *module = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    CHECK(module != NULL);
    return dlsym(module, name);
}
#endif

/* Wait up to a minute. */
#define UNTIL(test) \
    do { \
        int turns = 0; \
        while (!(test)) { \
            CHECK(turns++ < 6000); \
            pause_ms(10); \
        } \
    } while (0)

static inline int key_is(const eoc_error *error, const char *key) {
    return error->key_length == strlen(key) && memcmp(error->key, key, error->key_length) == 0;
}

static inline eoc_error last_error(void) {
    eoc_error error;
    INIT(error);
    OK(eoc_last_error(&error));
    return error;
}

static inline int text_is(eoc_text text, const char *expected) {
    return text.length == strlen(expected) && memcmp(text.data, expected, strlen(expected)) == 0;
}

static inline int same(eoc_revision a, eoc_revision b) {
    return a.revision == b.revision && a.calculation == b.calculation && a.external == b.external;
}

static inline eoc_revision current(eoc_document document) {
    eoc_document_info info;
    INIT(info);
    OK(eoc_document_info_get(document, &info));
    return info.revision;
}

static inline eoc_edit paragraph(const char *text) {
    eoc_edit edit;
    INIT(edit);
    edit.kind = EOC_EDIT_INSERT_PARAGRAPH;
    edit.text = text;
    edit.text_length = strlen(text);
    return edit;
}

static inline eoc_target object_target(uint64_t object) {
    eoc_target target;
    memset(&target, 0, sizeof(target));
    target.object = object;
    return target;
}

static inline uint64_t insert(eoc_document document, const char *text, eoc_revision *revision) {
    eoc_edit edit = paragraph(text);
    uint64_t object = 0;
    OK(eoc_document_edit(document, revision, &edit, 1, &object, revision));
    CHECK(object != 0);
    return object;
}

#endif
