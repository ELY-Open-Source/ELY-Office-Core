/* SPDX-License-Identifier: MIT */
/*
 * Opens a presentation with one slide, replaces text, draws the shapes and saves a copy. PICTURE is a PAM file.
 *
 * Usage: presentation INPUT OUTPUT PICTURE FONT
 */
#include "example.h"

enum { WIDTH = 960, HEIGHT = 720, SLIDE_WIDTH = 9144000, SLIDE_HEIGHT = 6858000, SHAPES = 64 };

static void write_picture(const char *path, eoc_bytes bytes, const eoc_tile *tile) {
    uint32_t row;
    FILE *file = fopen(path, "wbx");
    if (!file) fail(path);
    fprintf(file, "P7\nWIDTH %u\nHEIGHT %u\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n", tile->area.width,
            tile->area.height);
    /* Rows can be longer than their pixels. Colors are premultiplied, here on transparent black. */
    for (row = 0; row < tile->area.height; row++) {
        if (fwrite(bytes.data + row * tile->stride, 4, tile->area.width, file) != tile->area.width) fail(path);
    }
    if (fclose(file) != 0) fail(path);
}

/* The first painted pixel, in reading order. */
static eoc_rect find_ink(eoc_bytes bytes, const eoc_tile *tile) {
    eoc_rect at = {0, 0, 1, 1};
    for (at.y = 0; at.y < tile->area.height; at.y++) {
        for (at.x = 0; at.x < tile->area.width; at.x++) {
            if (bytes.data[at.y * tile->stride + at.x * 4 + 3] != 0) return at;
        }
    }
    fail("nothing painted");
    return at;
}

int main(int count, char **arguments) {
    eoc_engine engine = 0;
    eoc_document document;
    eoc_snapshot snapshot = 0;
    eoc_snapshot_info info;
    eoc_revision revision;
    eoc_target target;
    eoc_edit edit;
    eoc_view view = 0;
    eoc_viewport viewport;
    eoc_draw shapes[SHAPES];
    eoc_frame frame = 0;
    eoc_rect area = {0, 0, WIDTH, HEIGHT};
    eoc_buffer pixels = 0;
    eoc_bytes bytes;
    eoc_rect ink;
    eoc_tile tile;
    eoc_hit hit;
    uint8_t *font;
    uint64_t offset, length, index, used = 0;
    if (count != 5) fail("presentation INPUT OUTPUT PICTURE FONT");

    CALL(eoc_engine_create(EOC_ABI_VERSION, NULL, &engine));
    document = open_file(engine, arguments[1]);
    CALL(eoc_document_snapshot(document, &snapshot));
    target = find_text(snapshot, "R-17", &offset);
    edit = replace(target, offset, "R-17", "R-18");
    revision = current(document);
    CALL(eoc_document_edit(document, &revision, &edit, 1, NULL, &revision));

    font = read_file(arguments[4], &length);
    CALL(eoc_document_add_font(document, font, length));
    free(font);

    /* Shapes are drawn in the order given. Objects of a snapshot come in document order. */
    INIT(info);
    CALL(eoc_snapshot_info_get(snapshot, &info));
    for (index = 0; index < info.object_count && used < SHAPES; index++) {
        eoc_object_info object;
        INIT(object);
        CALL(eoc_snapshot_object(snapshot, index, &object));
        if (object.kind != EOC_OBJECT_DRAWING) continue;
        INIT(shapes[used]);
        shapes[used].kind = EOC_DRAW_OBJECT;
        shapes[used].object = object.object;
        shapes[used].rgba[3] = 255;
        used++;
    }
    CALL(eoc_snapshot_release(snapshot));

    CALL(eoc_view_attach(document, SLIDE_WIDTH, SLIDE_HEIGHT, &view));
    INIT(viewport);
    viewport.width = WIDTH;
    viewport.height = HEIGHT;
    viewport.zoom = 1;
    viewport.system_scale = 1;
    CALL(eoc_view_frame(view, &viewport, shapes, used, &frame));
    INIT(tile);
    CALL(eoc_frame_paint(frame, &area, &pixels, &tile));
    CALL(eoc_buffer_data(pixels, &bytes));
    write_picture(arguments[3], bytes, &tile);
    /* Hit testing uses the same frame as the picture. Only what is painted can be hit. */
    ink = find_ink(bytes, &tile);
    INIT(hit);
    CALL(eoc_view_hit(view, frame, ink.x + 0.5, ink.y + 0.5, &hit));
    CALL(eoc_buffer_release(pixels));
    printf("shapes %u hit %d\n", (unsigned)used, hit.object == target.object);
    CALL(eoc_frame_release(frame));
    CALL(eoc_view_release(view));

    save_copy(document, arguments[2]);
    CALL(eoc_engine_close(engine));
    return 0;
}
