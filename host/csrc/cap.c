// PipeWire consumer for a Mutter virtual monitor. The consumer's format decides the monitor's
// size and refresh rate, so cap_resize() resizes the live monitor.
#include <pipewire/pipewire.h>
#include <spa/debug/types.h>
#include <spa/param/buffers.h>
#include <spa/param/tag-utils.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/dynamic.h>
#include <spa/utils/string.h>
#include <stdio.h>
#include <stdlib.h>

static double spa_strtod_c(const char *s) { double v = 1; spa_atod(s, &v); return v; }

struct desc { uint64_t id; int fd; uint32_t w, h, stride, offset; uint64_t modifier; int64_t pts; };
typedef void (*frame_cb)(const struct desc *);
typedef void (*gone_cb)(uint64_t id);
typedef void (*scale_cb)(double);

static struct {
    struct pw_thread_loop *loop; struct pw_context *ctx; struct pw_core *core; struct pw_stream *st;
    struct spa_hook hook; struct spa_video_info_raw fmt;
    struct { uint64_t id; struct pw_buffer *b; } live[64];
    uint64_t next; uint32_t w, h, hz; double scale;
    frame_cb frame; gone_cb gone; scale_cb scaled;
} c;

static int params(struct spa_pod_builder *b, const struct spa_pod **p) {
    struct spa_pod_frame f; char s[32];
    snprintf(s, sizeof s, "%.4f", c.scale);
    for (char *q = s; *q; q++) if (*q == ',') *q = '.';
    // The scale tag has to precede the format: Mutter reads it when it applies the new size
    struct spa_dict_item it[] = { SPA_DICT_ITEM_INIT("org.gnome.preferred-scale", s) };
    spa_tag_build_start(b, &f, SPA_PARAM_Tag, SPA_DIRECTION_INPUT);
    spa_tag_build_add_dict(b, &SPA_DICT_INIT(it, 1));
    p[0] = spa_tag_build_end(b, &f);
    spa_pod_builder_push_object(b, &f, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(b, SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_Id(SPA_VIDEO_FORMAT_BGRx), 0);
    spa_pod_builder_prop(b, SPA_FORMAT_VIDEO_modifier, SPA_POD_PROP_FLAG_MANDATORY);
    spa_pod_builder_long(b, 0 /* DRM_FORMAT_MOD_LINEAR */);
    spa_pod_builder_add(b, SPA_FORMAT_VIDEO_size, SPA_POD_Rectangle(&SPA_RECTANGLE(c.w, c.h)),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_Fraction(&SPA_FRACTION(0, 1)),
        SPA_FORMAT_VIDEO_maxFramerate, SPA_POD_Fraction(&SPA_FRACTION(c.hz, 1)), 0);
    p[1] = spa_pod_builder_pop(b, &f);
    return 2;
}

static void on_param(void *u, uint32_t id, const struct spa_pod *p) {
    if (!p) return;
    if (id == SPA_PARAM_Tag) {
        struct spa_tag_info ti; void *state = NULL;
        while (spa_tag_parse(p, &ti, &state) == 1) {
            struct spa_dict d = SPA_DICT_INIT(NULL, 0);
            if (ti.direction != SPA_DIRECTION_OUTPUT || spa_tag_info_parse(&ti, &d, NULL) < 0 || d.n_items > 32) continue;
            struct spa_dict_item items[32];
            spa_tag_info_parse(&ti, &d, items);
            const char *s = spa_dict_lookup(&d, "org.gnome.scale");
            if (s) c.scaled(spa_strtod_c(s));
        }
        return;
    }
    if (id != SPA_PARAM_Format || spa_format_video_raw_parse(p, &c.fmt) < 0) return;
    fprintf(stderr, "pipewire: %ux%u, max %u/%u Hz, modifier %lx\n", c.fmt.size.width, c.fmt.size.height,
            c.fmt.max_framerate.num, c.fmt.max_framerate.denom, c.fmt.modifier);
    uint8_t buf[1024]; struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf); const struct spa_pod *o[2];
    o[0] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(6, 3, 8),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(1 << SPA_DATA_DmaBuf));
    o[1] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header), SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));
    pw_stream_update_params(c.st, o, 2);
}
static void on_add(void *u, struct pw_buffer *b) {
    for (int i = 0; i < 64; i++) if (!c.live[i].b) {
        c.live[i].b = b; c.live[i].id = ++c.next; b->user_data = (void *)(uintptr_t)c.next; return;
    }
}
static void on_remove(void *u, struct pw_buffer *b) {
    for (int i = 0; i < 64; i++) if (c.live[i].b == b) { c.live[i].b = NULL; c.gone(c.live[i].id); }
}
static void on_process(void *u) {
    struct pw_buffer *b, *n = NULL;
    while ((b = pw_stream_dequeue_buffer(c.st))) {
        struct spa_meta_header *h = spa_buffer_find_meta_data(b->buffer, SPA_META_Header, sizeof *h);
        struct spa_data *d = &b->buffer->datas[0];
        if ((h && h->flags & SPA_META_HEADER_FLAG_CORRUPTED) || d->chunk->flags & SPA_CHUNK_FLAG_CORRUPTED || d->type != SPA_DATA_DmaBuf) {
            pw_stream_queue_buffer(c.st, b); continue;
        }
        if (n) pw_stream_queue_buffer(c.st, n);   // only the newest frame matters
        n = b;
    }
    if (!n) return;
    struct spa_meta_header *h = spa_buffer_find_meta_data(n->buffer, SPA_META_Header, sizeof *h);
    struct spa_data *d = &n->buffer->datas[0];
    struct desc o = { (uintptr_t)n->user_data, d->fd, c.fmt.size.width, c.fmt.size.height, d->chunk->stride,
                      d->chunk->offset, c.fmt.modifier, h ? h->pts : 0 };
    c.frame(&o);
}
static void on_state(void *u, enum pw_stream_state o, enum pw_stream_state s, const char *e) {
    fprintf(stderr, "pipewire: %s%s%s\n", pw_stream_state_as_string(s), e ? ": " : "", e ? e : "");
}
static const struct pw_stream_events ev = { PW_VERSION_STREAM_EVENTS, .param_changed = on_param, .add_buffer = on_add,
    .remove_buffer = on_remove, .process = on_process, .state_changed = on_state };

int cap_start(uint32_t node, uint32_t w, uint32_t h, uint32_t hz, double scale, frame_cb f, gone_cb g, scale_cb s) {
    c.w = w; c.h = h; c.hz = hz; c.scale = scale; c.frame = f; c.gone = g; c.scaled = s;
    pw_init(NULL, NULL);
    c.loop = pw_thread_loop_new("capture", NULL);
    c.ctx = pw_context_new(pw_thread_loop_get_loop(c.loop), NULL, 0);
    pw_thread_loop_lock(c.loop); pw_thread_loop_start(c.loop);
    c.core = pw_context_connect(c.ctx, NULL, 0);
    if (!c.core) { pw_thread_loop_unlock(c.loop); return -1; }
    c.st = pw_stream_new(c.core, "monitor-host", pw_properties_new(PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY, "Capture", NULL));
    pw_stream_add_listener(c.st, &c.hook, &ev, NULL);
    uint8_t buf[2048]; struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf); const struct spa_pod *p[2];
    int r = pw_stream_connect(c.st, PW_DIRECTION_INPUT, node, PW_STREAM_FLAG_AUTOCONNECT, p, params(&b, p));
    pw_thread_loop_unlock(c.loop);
    return r;
}
void cap_resize(uint32_t w, uint32_t h, uint32_t hz, double scale) {
    pw_thread_loop_lock(c.loop);
    c.w = w; c.h = h; c.hz = hz; c.scale = scale;
    uint8_t buf[2048]; struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf); const struct spa_pod *p[2];
    pw_stream_update_params(c.st, p, params(&b, p));
    pw_thread_loop_unlock(c.loop);
}
// Safe to call for a buffer that has since been removed
void cap_release(uint64_t id) {
    pw_thread_loop_lock(c.loop);
    for (int i = 0; i < 64; i++) if (c.live[i].b && c.live[i].id == id) pw_stream_queue_buffer(c.st, c.live[i].b);
    pw_thread_loop_unlock(c.loop);
}
