// Receives ASTC frames, uploads and shows them, and reports how long each stage took.
#include <jni.h>
#include <android/log.h>
#include <android/native_window_jni.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl31.h>
#include <GLES2/gl2ext.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <errno.h>
#include <stddef.h>
#include <string.h>
#include <time.h>
#include <algorithm>
#define LOG(...) __android_log_print(ANDROID_LOG_INFO, "bench", __VA_ARGS__)

struct Hdr { uint32_t magic, type, seq, len; uint32_t w, h, bs, pad; uint64_t r[4]; };
struct Ack { uint32_t seq, presentSeq; int64_t readNs, gpuNs, swapNs, presentNs, uploadNs; uint64_t r; };
static_assert(sizeof(Hdr) == 64 && sizeof(Ack) == 56);
enum { PING, SINK, FRAME, QUIT };
static int64_t now() { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }
static bool aoa; static int fd; static size_t maxRead;

static bool rd(uint8_t* p, size_t n) {
    while (n) {
        // Accessory reads must be whole USB packets. Buffers have 1 KiB of slack.
        ssize_t r = read(fd, p, aoa ? std::min<size_t>(256 << 10, (n + 1023) & ~1023) : n);
        if (r <= 0) { if (r < 0 && errno == EINTR) continue; LOG("read %zd errno %d", r, errno); return false; }
        maxRead = std::max<size_t>(maxRead, r);
        p += r; n -= std::min<size_t>(r, n);
    }
    return true;
}
static GLuint sh(GLenum t, const char* s) {
    GLuint x = glCreateShader(t); glShaderSource(x, 1, &s, 0); glCompileShader(x);
    GLint ok; glGetShaderiv(x, GL_COMPILE_STATUS, &ok); if (!ok) { char l[512]; glGetShaderInfoLog(x, 512, 0, l); LOG("%s", l); }
    return x;
}

extern "C" JNIEXPORT void JNICALL Java_dev_monitor_bench_Main_run(JNIEnv* env, jclass, jobject surf, jint afd) {
    EGLDisplay d = eglGetDisplay(EGL_DEFAULT_DISPLAY); eglInitialize(d, 0, 0);
    EGLint ca[] = {EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_MUTABLE_RENDER_BUFFER_BIT_KHR, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT, EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_NONE}, n; EGLConfig c;
    eglChooseConfig(d, ca, &c, 1, &n);
    EGLint xa[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_CONTEXT_PRIORITY_LEVEL_IMG, EGL_CONTEXT_PRIORITY_HIGH_IMG, EGL_NONE};
    EGLContext ctx = eglCreateContext(d, c, 0, xa);
    ANativeWindow* win = ANativeWindow_fromSurface(env, surf);
    EGLSurface es = eglCreateWindowSurface(d, c, win, 0);
    eglMakeCurrent(d, es, es, ctx); eglSwapInterval(d, 0);
    eglSurfaceAttrib(d, es, EGL_TIMESTAMPS_ANDROID, EGL_TRUE);
    auto nextId = (PFNEGLGETNEXTFRAMEIDANDROIDPROC)eglGetProcAddress("eglGetNextFrameIdANDROID");
    auto stamps = (PFNEGLGETFRAMETIMESTAMPSANDROIDPROC)eglGetProcAddress("eglGetFrameTimestampsANDROID");
    auto bufStorage = (PFNGLBUFFERSTORAGEEXTPROC)eglGetProcAddress("glBufferStorageEXT");

    const int W = 2960, H = 1848; const size_t CAP = 6 << 20;
    GLuint tex[2]; glGenTextures(2, tex);
    GLenum fmt[2] = {GL_COMPRESSED_RGBA_ASTC_4x4_KHR, GL_COMPRESSED_RGBA_ASTC_6x6_KHR};
    for (int i = 0; i < 2; i++) { glBindTexture(GL_TEXTURE_2D, tex[i]); glTexStorage2D(GL_TEXTURE_2D, 1, fmt[i], W, H);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR); }
    // Persistently mapped, so USB data lands straight in GPU-visible memory
    GLuint pbo[3]; uint8_t* map[3]; glGenBuffers(3, pbo);
    for (int i = 0; i < 3; i++) { glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[i]);
        GLbitfield f = GL_MAP_WRITE_BIT | GL_MAP_PERSISTENT_BIT_EXT | GL_MAP_COHERENT_BIT_EXT;
        bufStorage(GL_PIXEL_UNPACK_BUFFER, CAP, 0, f); map[i] = (uint8_t*)glMapBufferRange(GL_PIXEL_UNPACK_BUFFER, 0, CAP, f); }
    GLuint p = glCreateProgram();
    glAttachShader(p, sh(GL_VERTEX_SHADER, "#version 310 es\nout vec2 u;void main(){vec2 q=vec2(gl_VertexID&1,gl_VertexID>>1)*2.;u=vec2(q.x,1.-q.y);gl_Position=vec4(q*2.-1.,0,1);}"));
    glAttachShader(p, sh(GL_FRAGMENT_SHADER, "#version 310 es\nprecision highp float;uniform sampler2D t;in vec2 u;out vec4 o;void main(){o=vec4(texture(t,u).rgb,1);}"));
    glLinkProgram(p); glUseProgram(p);
    GLuint vao; glGenVertexArrays(1, &vao); glBindVertexArray(vao);
    LOG("GL ready: %s, glerr %x, map %p", glGetString(GL_RENDERER), glGetError(), map[0]);

    aoa = afd >= 0; fd = afd; int ls = -1;
    if (!aoa) {
        ls = socket(AF_UNIX, SOCK_STREAM, 0); sockaddr_un a{}; a.sun_family = AF_UNIX; memcpy(a.sun_path + 1, "monbench", 8);
        if (bind(ls, (sockaddr*)&a, offsetof(sockaddr_un, sun_path) + 9) || listen(ls, 1)) LOG("bind errno %d", errno);
        LOG("listening"); fd = accept(ls, 0, 0);
    } else LOG("accessory open");

    static uint8_t hb[16384 + 1024];
    EGLuint64KHR ids[16] = {}; int64_t recv[16] = {}; uint32_t seqs[16] = {}; uint32_t f = 0, front = 0;
    for (;;) {
        if (!rd(hb, sizeof(Hdr))) break;  // always its own short USB packet
        Hdr h; memcpy(&h, hb, sizeof h);
        int64_t t0 = now();
        if (h.magic != 0x4e4f4d31 || h.len > CAP - 1024) { LOG("bad header %x", h.magic); break; }
        if (h.type == QUIT) break;
        uint8_t* dst = map[f % 3];
        if (h.len && !rd(dst, h.len)) break;
        Ack a{}; a.seq = h.seq; int64_t t1 = now(); a.readNs = t1 - t0;
        if (h.type == FRAME) {
            if (h.pad != front) {
                front = h.pad;
                EGLBoolean ok = eglSurfaceAttrib(d, es, EGL_RENDER_BUFFER, front ? EGL_SINGLE_BUFFER : EGL_BACK_BUFFER);
                eglSurfaceAttrib(d, es, EGL_FRONT_BUFFER_AUTO_REFRESH_ANDROID, front);
                eglSwapBuffers(d, es); EGLint rb = 0; eglQueryContext(d, ctx, EGL_RENDER_BUFFER, &rb);
                LOG("front-buffer mode %u: ok=%d, active=%d", front, ok, rb == EGL_SINGLE_BUFFER);
            }
            int k = h.bs == 6;
            glBindTexture(GL_TEXTURE_2D, tex[k]); glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[f % 3]);
            glCompressedTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, h.w, h.h, fmt[k], h.len, 0);
            glFinish(); a.uploadNs = now() - t1;
            // The surface can rotate or fold at any time: re-read its size, keep the aspect ratio
            EGLint sw, sh; eglQuerySurface(d, es, EGL_WIDTH, &sw); eglQuerySurface(d, es, EGL_HEIGHT, &sh);
            int vw = std::min(sw, sh * W / H), vh = std::min(sh, sw * H / W);
            if (!front) glClear(GL_COLOR_BUFFER_BIT);
            glViewport((sw - vw) / 2, (sh - vh) / 2, vw, vh);
            glDrawArrays(GL_TRIANGLES, 0, 3); glFinish();
            int64_t t2 = now(); a.gpuNs = t2 - t1;
            if (front) { if (write(fd, &a, sizeof a) != sizeof a) break; f++; continue; }
            nextId(d, es, &ids[f % 16]); recv[f % 16] = t0; seqs[f % 16] = h.seq;
            eglSwapBuffers(d, es); a.swapNs = now() - t2;
            if (f >= 5) { int q = (f - 5) % 16; EGLint nm = EGL_DISPLAY_PRESENT_TIME_ANDROID; EGLnsecsANDROID v = -1;
                EGLBoolean ok = stamps(d, es, ids[q], 1, &nm, &v);
                if (f == 100) LOG("timestamps ok=%d err=%x v=%lld id=%llu", ok, ok ? 0 : eglGetError(), (long long)v, (unsigned long long)ids[q]);
                if (ok && v > 0) { a.presentNs = v - recv[q]; a.presentSeq = seqs[q]; } }
            f++;
            if (f == 1) LOG("first frame, glerr %x", glGetError());
        }
        if (write(fd, &a, sizeof a) != sizeof a) break;
    }
    LOG("done, %u frames, glerr %x, largest read %zu", f, glGetError(), maxRead);
    close(fd); if (ls >= 0) close(ls);
    eglMakeCurrent(d, 0, 0, 0); eglDestroySurface(d, es); eglDestroyContext(d, ctx); ANativeWindow_release(win);
}
