/*
 * Edits a document of this process and one of a worker with the same operations. Arguments: worker program, folder for
 * the files of the workers.
 */
#include "support.h"

/* Where the document lives. Without a worker, number is a handle of this process. */
typedef struct {
    eoc_worker worker;
    uint64_t number;
    eoc_revision revision;
} place;

static eoc_field field(const char *name, uint32_t kind) {
    eoc_field field;
    memset(&field, 0, sizeof(field));
    field.name = name;
    field.name_length = name == NULL ? 0 : strlen(name);
    field.kind = kind;
    return field;
}

static eoc_field integer(const char *name, int64_t value) {
    eoc_field whole = field(name, EOC_FIELD_INTEGER);
    whole.integer = value;
    return whole;
}

static eoc_field boolean(const char *name, int value) {
    eoc_field truth = field(name, EOC_FIELD_BOOLEAN);
    truth.integer = value;
    return truth;
}

static eoc_field number(const char *name, double value) {
    eoc_field real = field(name, EOC_FIELD_NUMBER);
    real.number = value;
    return real;
}

static eoc_field with(const char *name, uint32_t kind, const void *data, uint64_t length) {
    eoc_field whole = field(name, kind);
    whole.data = data;
    whole.length = length;
    return whole;
}

static eoc_field word(const char *name, const char *text) { return with(name, EOC_FIELD_TEXT, text, strlen(text)); }

#define COUNT(array) (sizeof(array) / sizeof((array)[0]))
#define LIST(name, items) with(name, EOC_FIELD_LIST, items, COUNT(items))
#define RECORD(name, fields) with(name, EOC_FIELD_RECORD, fields, COUNT(fields))

static eoc_operation operation(const char *name, const eoc_field *fields, uint64_t count) {
    eoc_operation operation;
    INIT(operation);
    operation.name = name;
    operation.name_length = strlen(name);
    operation.fields = fields;
    operation.count = count;
    return operation;
}

static eoc_status apply(place *at, const eoc_operation *operations, uint64_t count) {
    if (at->worker != 0)
        return eoc_worker_apply(at->worker, at->number, &at->revision, operations, count, &at->revision);
    return eoc_document_apply(at->number, &at->revision, operations, count, &at->revision);
}

#define DO(at, name, fields) \
    do { \
        eoc_operation one = operation(name, fields, COUNT(fields)); \
        uint64_t before = (at)->revision.revision; \
        OK(apply(at, &one, 1)); \
        CHECK((at)->revision.revision == before + 1); \
    } while (0)

static uint64_t items(const place *at, uint32_t kind, uint64_t *ids, uint64_t room) {
    uint64_t count = 0;
    if (at->worker != 0)
        OK(eoc_worker_items(at->worker, at->number, &at->revision, kind, ids, room, &count));
    else
        OK(eoc_document_items(at->number, &at->revision, kind, ids, room, &count));
    return count;
}

/* The only item of this kind that the last step made. */
static int64_t made(const place *at, uint32_t kind) {
    uint64_t id = 0;
    CHECK(items(at, kind, &id, 1) == 1 && id != 0);
    return (int64_t)id;
}

static int64_t object_at(const place *at, uint64_t index) {
    eoc_object_info info;
    INIT(info);
    if (at->worker != 0) {
        OK(eoc_worker_object(at->worker, at->number, &at->revision, index, &info));
    } else {
        eoc_snapshot snapshot = 0;
        OK(eoc_document_snapshot(at->number, &snapshot));
        OK(eoc_snapshot_object(snapshot, index, &info));
        OK(eoc_snapshot_release(snapshot));
    }
    return (int64_t)info.object;
}

static void refused(place *at, const eoc_operation *operations, uint64_t count, uint32_t index, const char *key) {
    eoc_revision before = at->revision;
    eoc_error error;
    CHECK(apply(at, operations, count) == EOC_INVALID_ARGUMENT);
    error = last_error();
    CHECK(error.edit_index == index && key_is(&error, key) && same(before, at->revision));
}

static void edit_text(place *at) {
    eoc_field first[] = {word("text", "One")};
    eoc_field second[] = {word("text", "Two"), field("before", EOC_FIELD_NOTHING)};
    eoc_operation both[2];
    eoc_field mistyped[] = {integer("text", 1)};
    eoc_field unknown[] = {word("text", "One"), word("mode", "fast")};
    eoc_field twice[] = {word("text", "One"), word("text", "Two")};

    both[0] = operation("insert_paragraph", first, COUNT(first));
    both[1] = operation("insert_paragraph", second, COUNT(second));
    /* A new document has an empty paragraph already. */
    OK(apply(at, both, 2));
    CHECK(items(at, EOC_ITEMS_NEW_OBJECTS, NULL, 0) == 2);

    both[1] = operation("insert_paragraph", mistyped, COUNT(mistyped));
    refused(at, both, 2, 1, "operation.field.text");
    both[1] = operation("insert_paragraph", NULL, 0);
    refused(at, both, 2, 1, "operation.field.text");
    both[1] = operation("insert_paragraph", unknown, COUNT(unknown));
    refused(at, both, 2, 1, "operation.unknown_field");
    both[1] = operation("insert_paragraph", twice, COUNT(twice));
    refused(at, both, 2, 1, "operation.unknown_field");
    both[1] = operation("erase", first, COUNT(first));
    refused(at, both, 2, 1, "operation.name");

    {
        eoc_field bytes[] = {integer(NULL, 0), integer(NULL, 3)};
        eoc_field target[] = {integer("object", object_at(at, 1)), LIST("bytes", bytes)};
        eoc_field format[] = {boolean("bold", 1), number("size_pt", 10.5), word("color", "1F4E79")};
        eoc_field fields[] = {RECORD("target", target), RECORD("format", format)};
        DO(at, "format_text", fields);
    }
    {
        /* A style without a name has no form in any file, so the edit is refused and nothing changes. */
        eoc_field format[] = {boolean("italic", 1)};
        eoc_field style[] = {RECORD("format", format)};
        eoc_operation one = operation("insert_style", style, COUNT(style));
        eoc_revision before = at->revision;
        eoc_error error;
        CHECK(apply(at, &one, 1) == EOC_UNSUPPORTED);
        error = last_error();
        CHECK(error.edit_index == 0 && key_is(&error, "model.format_loss.style") && same(before, at->revision));
    }
    {
        eoc_field format[] = {word("alignment", "center")};
        eoc_field fields[] = {integer("object", object_at(at, 1)), RECORD("format", format)};
        DO(at, "set_paragraph_format", fields);
    }
    {
        eoc_field bytes[] = {integer(NULL, 0), integer(NULL, 3)};
        eoc_field target[] = {integer("object", object_at(at, 1)), LIST("bytes", bytes)};
        eoc_field comment[] = {RECORD("target", target), word("author", "A"), integer("created_unix_ms", 1790000000000),
                               word("text", "Why?")};
        DO(at, "insert_comment", comment);
    }
    {
        eoc_field reply[] = {integer("comment", made(at, EOC_ITEMS_COMMENTS)), word("author", "B"),
                             integer("created_unix_ms", 1790000060000), word("text", "So.")};
        DO(at, "reply_to_comment", reply);
    }
    {
        eoc_field table[] = {integer("before", object_at(at, 1)), integer("rows", 2), integer("columns", 2)};
        DO(at, "insert_table", table);
    }
}

static void edit_sheet(place *at) {
    int64_t sheet = object_at(at, 0);
    eoc_field name[] = {integer("sheet", sheet), word("name", "Data")};
    eoc_field formula[] = {word("formula", "=A1*2")};
    eoc_field first[2], second[2], rows[2], range[] = {integer(NULL, 0), integer(NULL, 0), integer(NULL, 2), integer(NULL, 2)};
    eoc_field key[] = {integer("column", 0), boolean("descending", 0)};
    eoc_field keys[1];

    DO(at, "rename_sheet", name);
    first[0] = number(NULL, 2.5);
    first[1] = RECORD(NULL, formula);
    second[0] = integer(NULL, 1);
    second[1] = field(NULL, EOC_FIELD_NOTHING);
    rows[0] = LIST(NULL, first);
    rows[1] = LIST(NULL, second);
    {
        eoc_field values[] = {integer("sheet", sheet), LIST("range", range), LIST("values", rows)};
        DO(at, "set_range", values);
    }
    {
        eoc_field wide[] = {integer("sheet", sheet), word("range", "A1:C2"), LIST("values", rows)};
        eoc_operation one = operation("set_range", wide, COUNT(wide));
        refused(at, &one, 1, 0, "operation.range_size");
    }
    keys[0] = RECORD(NULL, key);
    {
        eoc_field sort[] = {integer("sheet", sheet), word("range", "A1:A2"), LIST("keys", keys)};
        DO(at, "sort_rows", sort);
    }
    {
        eoc_field total[] = {word("name", "Total"), word("source", "=Data!$A$1")};
        DO(at, "define_name", total);
    }
    {
        eoc_field more[] = {word("name", "More")};
        DO(at, "add_sheet", more);
    }
}

static eoc_field emu(const char *name, int eighths) { return integer(name, (int64_t)eighths * 114300); }

static void edit_slides(place *at) {
    static const uint8_t picture[] = {
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 253, 212, 154,
        115, 0, 0, 0, 17, 73, 68, 65, 84, 120, 218, 99, 56, 160, 160, 0, 68, 12, 96, 242, 0, 0, 28, 14, 4, 1, 98, 124, 128,
        90, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    };
    eoc_field first[] = {integer("at", 1)};
    eoc_field objects[2];
    uint64_t slides[2] = {0, 0};
    uint64_t before = items(at, EOC_ITEMS_SLIDES, NULL, 0);
    int index;

    DO(at, "insert_slide", first);
    CHECK(items(at, EOC_ITEMS_SLIDES, slides, 1) == before + 1 && slides[0] != 0 && slides[1] == 0);
    for (index = 0; index < 2; index++) {
        eoc_field frame[] = {emu("left_emu", 4 + 20 * index), emu("top_emu", 8 + 4 * index), emu("width_emu", 8), emu("height_emu", 8)};
        eoc_field box[] = {word("kind", "text_box"), word("text", "Words")};
        eoc_field image[] = {word("kind", "picture"), with("data", EOC_FIELD_BYTES, picture, sizeof(picture)), word("alt_text", "Two colors")};
        eoc_field drawing[] = {integer("slide", (int64_t)slides[0]), RECORD("frame", frame), index == 0 ? RECORD("figure", box) : RECORD("figure", image)};
        DO(at, "insert_drawing", drawing);
        objects[index] = integer(NULL, made(at, EOC_ITEMS_NEW_OBJECTS));
    }
    {
        eoc_field align[] = {integer("slide", (int64_t)slides[0]), LIST("objects", objects), word("align", "top"), word("to", "selection")};
        DO(at, "align_objects", align);
    }
    {
        eoc_field effect[] = {word("kind", "morph"), word("mode", "word")};
        eoc_field transition[] = {RECORD("effect", effect), integer("duration_ms", 900)};
        eoc_field all[] = {RECORD("transition", transition)};
        DO(at, "set_all_transitions", all);
    }
}

static void both(eoc_engine engine, const char *program, const char *folder, uint32_t app, uint32_t format, void (*edit)(place *)) {
    eoc_worker_options options;
    eoc_worker_document_info info;
    char directory[1024];
    place here, there;

    memset(&here, 0, sizeof(here));
    OK(eoc_document_create(engine, format, EOC_VARIANT_DEFAULT, &here.number));
    here.revision = current(here.number);
    edit(&here);
    OK(eoc_document_close(here.number));

    CHECK(snprintf(directory, sizeof(directory), "%s/operations-%u", folder, app) < (int)sizeof(directory));
    INIT(options);
    options.program = program;
    options.program_length = strlen(program);
    options.directory = directory;
    options.directory_length = strlen(directory);
    options.app = app;
    memset(&there, 0, sizeof(there));
    OK(eoc_worker_start(engine, &options, &there.worker));
    OK(eoc_worker_create(there.worker, format, EOC_VARIANT_DEFAULT, &there.number));
    INIT(info);
    OK(eoc_worker_document_info_get(there.worker, there.number, &info));
    there.revision = info.revision;
    edit(&there);
    OK(eoc_worker_discard_document(there.worker, there.number));
    OK(eoc_worker_close(there.worker));
    CHECK(here.revision.revision == there.revision.revision);
}

int main(int count, char **arguments) {
    eoc_version_info version;
    eoc_engine engine = 0;
    CHECK(count == 3);
    INIT(version);
    OK(eoc_version(&version));
    CHECK(version.features & EOC_FEATURE_OPERATIONS);
    OK(eoc_engine_create(EOC_ABI_VERSION, NULL, &engine));
    both(engine, arguments[1], arguments[2], EOC_APP_DOC, EOC_FORMAT_DOCX, edit_text);
    both(engine, arguments[1], arguments[2], EOC_APP_TABLE, EOC_FORMAT_XLSX, edit_sheet);
    both(engine, arguments[1], arguments[2], EOC_APP_SHOW, EOC_FORMAT_PPTX, edit_slides);
    OK(eoc_engine_close(engine));
    puts("done");
    return 0;
}
