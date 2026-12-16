// Receives ASTC rectangles and draws them straight into the visible (front) buffer.
// The front buffer is the only copy of the picture: after a surface change the PC resends everything.
#include <jni.h>
#include <android/log.h>
#include <android/native_window_jni.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl31.h>
#include <GLES2/gl2ext.h>
#include <sys/eventfd.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <errno.h>
#include <poll.h>
#include <stddef.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <condition_variable>
#include <mutex>
#include <thread>
#include <vector>
#define LOG(...) __android_log_print(ANDROID_LOG_INFO, "monitor", __VA_ARGS__)

static const uint32_t MAGIC = 0x4e4f4d32;
enum { FRAME = 1, PING = 2 };
enum { HELLO = 1, ACK = 2, PONG = 3, TOUCH = 4 };
struct Hdr { uint32_t magic, type, seq, len, w, h, bs, n; int64_t t; uint64_t r[3]; };
struct Out { uint32_t magic, type, a, b; int64_t q[6]; };
struct Rect { uint16_t x, y, w, h; uint32_t off, pad; };
static_assert(sizeof(Hdr) == 64 && sizeof(Out) == 64 && sizeof(Rect) == 16);

static std::mutex mu; static std::condition_variable cv;
static ANativeWindow* want; static int wantW, wantH, wantHz, wantDpi; static uint64_t wantGen, doneGen;
static int wake = -1;
static std::mutex sendMu; static int client = -1;

static int64_t now() { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }
static void sendAll(const void* p, size_t n) {
    std::lock_guard<std::mutex> l(sendMu);
    if (client >= 0) send(client, p, n, MSG_NOSIGNAL);
}
static void send4(uint32_t type, uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
    uint32_t v[16] = {MAGIC, type, a, b, c, d}; sendAll(v, sizeof v);
}

static EGLDisplay dpy; static EGLConfig cfg; static EGLContext ctx; static EGLSurface es = EGL_NO_SURFACE, pb;
static int W, H; static GLuint prog, pbo[3], tex[2]; static uint8_t* map[3]; static int tw[2], th[2], uRect, uSize;
static const size_t CAP = 12 << 20;
static const int BLOCK[2] = {4, 6};
static const GLenum FMT[2] = {GL_COMPRESSED_RGBA_ASTC_4x4_KHR, GL_COMPRESSED_RGBA_ASTC_6x6_KHR};

static GLuint sh(GLenum t, const char* s) {
    GLuint x = glCreateShader(t); glShaderSource(x, 1, &s, 0); glCompileShader(x);
    GLint ok; glGetShaderiv(x, GL_COMPILE_STATUS, &ok); if (!ok) { char l[512]; glGetShaderInfoLog(x, 512, 0, l); LOG("%s", l); }
    return x;
}
static void initGl() {
    dpy = eglGetDisplay(EGL_DEFAULT_DISPLAY); eglInitialize(dpy, 0, 0);
    EGLint ca[] = {EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT | EGL_MUTABLE_RENDER_BUFFER_BIT_KHR, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
                   EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_NONE}, n = 0;
    if (!eglChooseConfig(dpy, ca, &cfg, 1, &n) || !n) LOG("no front-buffer config");
    EGLint xa[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_CONTEXT_PRIORITY_LEVEL_IMG, EGL_CONTEXT_PRIORITY_HIGH_IMG, EGL_NONE};
    ctx = eglCreateContext(dpy, cfg, 0, xa);
    EGLint pa[] = {EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE}; pb = eglCreatePbufferSurface(dpy, cfg, pa);
    eglMakeCurrent(dpy, pb, pb, ctx);
    auto bufStorage = (PFNGLBUFFERSTORAGEEXTPROC)eglGetProcAddress("glBufferStorageEXT");
    glGenBuffers(3, pbo);
    for (int i = 0; i < 3; i++) { glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[i]);
        GLbitfield f = GL_MAP_WRITE_BIT | GL_MAP_PERSISTENT_BIT_EXT | GL_MAP_COHERENT_BIT_EXT;
        bufStorage(GL_PIXEL_UNPACK_BUFFER, CAP, 0, f); map[i] = (uint8_t*)glMapBufferRange(GL_PIXEL_UNPACK_BUFFER, 0, CAP, f); }
    prog = glCreateProgram();
    glAttachShader(prog, sh(GL_VERTEX_SHADER, "#version 310 es\nuniform vec4 r;uniform vec2 s;void main(){"
        "vec2 p=(r.xy+r.zw*vec2(gl_VertexID&1,gl_VertexID>>1))/s;gl_Position=vec4(p.x*2.-1.,1.-p.y*2.,0,1);}"));
    glAttachShader(prog, sh(GL_FRAGMENT_SHADER, "#version 310 es\nprecision highp float;precision highp int;uniform highp sampler2D t;uniform vec2 s;out vec4 o;"
        "void main(){o=vec4(texelFetch(t,ivec2(gl_FragCoord.x,s.y-gl_FragCoord.y),0).rgb,1);}"));
    glLinkProgram(prog); glUseProgram(prog); uRect = glGetUniformLocation(prog, "r"); uSize = glGetUniformLocation(prog, "s");
    GLuint vao; glGenVertexArrays(1, &vao); glBindVertexArray(vao);
    LOG("GL: %s, err %x", glGetString(GL_RENDERER), glGetError());
}

// Applies a surface change requested by the UI thread. Runs on the render thread.
static void applySurface() {
    ANativeWindow* w; int hz, dpi;
    {
        std::lock_guard<std::mutex> l(mu);
        if (doneGen == wantGen) return;
        eglMakeCurrent(dpy, pb, pb, ctx);
        if (es != EGL_NO_SURFACE) { eglDestroySurface(dpy, es); es = EGL_NO_SURFACE; }
        w = want; want = nullptr; W = wantW; H = wantH; hz = wantHz; dpi = wantDpi;
        if (w) {
            es = eglCreateWindowSurface(dpy, cfg, w, 0); ANativeWindow_release(w);
            eglMakeCurrent(dpy, es, es, ctx);
            eglSurfaceAttrib(dpy, es, EGL_RENDER_BUFFER, EGL_SINGLE_BUFFER);
            eglSurfaceAttrib(dpy, es, EGL_FRONT_BUFFER_AUTO_REFRESH_ANDROID, EGL_TRUE);
            glViewport(0, 0, W, H); glClearColor(0, 0, 0, 1); glClear(GL_COLOR_BUFFER_BIT);
            eglSwapBuffers(dpy, es);          // enters single-buffer mode
            glClear(GL_COLOR_BUFFER_BIT); glFinish();
            EGLint rb = 0, sw = 0, sh = 0; eglQueryContext(dpy, ctx, EGL_RENDER_BUFFER, &rb);
            eglQuerySurface(dpy, es, EGL_WIDTH, &sw); eglQuerySurface(dpy, es, EGL_HEIGHT, &sh);
            LOG("surface %dx%d (egl %dx%d) %d Hz %d dpi, front buffer %s, err %x", W, H, sw, sh, hz, dpi, rb == EGL_SINGLE_BUFFER ? "on" : "OFF", eglGetError());
        }
        doneGen = wantGen;
    }
    cv.notify_all();
    if (es != EGL_NO_SURFACE) send4(HELLO, W, H, hz, dpi);
}
// Waits until fd is readable, applying surface changes meanwhile
static bool waitFd(int fd) {
    for (;;) {
        applySurface();
        pollfd p[2] = {{fd, POLLIN, 0}, {wake, POLLIN, 0}};
        if (poll(p, 2, -1) < 0 && errno != EINTR) return false;
        if (p[1].revents) { uint64_t v; read(wake, &v, 8); continue; }
        if (p[0].revents) return true;
    }
}
static bool rd(int fd, void* p, size_t n) {
    for (uint8_t* b = (uint8_t*)p; n;) { ssize_t r = recv(fd, b, n, 0); if (r <= 0) { if (r < 0 && errno == EINTR) continue; return false; } b += r; n -= r; }
    return true;
}

static void serve(int fd) {
    std::vector<Rect> rects; uint32_t f = 0;
    for (;;) {
        Hdr h;
        if (!waitFd(fd) || !rd(fd, &h, sizeof h) || h.magic != MAGIC) return;
        if (h.type == PING) { Out o{MAGIC, PONG, 0, 0, {h.t, now()}}; sendAll(&o, sizeof o); continue; }
        if (h.type != FRAME || h.len > CAP || h.n > 65536) return;
        int64_t t0 = now(); int b = f++ % 3, k = h.bs == 6;
        rects.resize(h.n);
        if (!rd(fd, rects.data(), h.n * sizeof(Rect)) || !rd(fd, map[b], h.len)) return;
        int64_t t1 = now(), t2 = 0;
        applySurface();
        if (es != EGL_NO_SURFACE && (int)h.w == W && (int)h.h == H) {   // frames for an old size are dropped
            int px = h.bs * 8, w = (W + px - 1) / px * px, hh = (H + px - 1) / px * px;
            if (tw[k] != w || th[k] != hh) {
                glDeleteTextures(1, &tex[k]); glGenTextures(1, &tex[k]); glBindTexture(GL_TEXTURE_2D, tex[k]);
                glTexStorage2D(GL_TEXTURE_2D, 1, FMT[k], w, hh); tw[k] = w; th[k] = hh;
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST); glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            }
            glBindTexture(GL_TEXTURE_2D, tex[k]); glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[b]);
            for (auto& r : rects) glCompressedTexSubImage2D(GL_TEXTURE_2D, 0, r.x, r.y, r.w, r.h, FMT[k], r.w / h.bs * (r.h / h.bs) * 16, (void*)(uintptr_t)r.off);
            glUniform2f(uSize, W, H);
            for (auto& r : rects) { glUniform4f(uRect, r.x, r.y, r.w, r.h); glDrawArrays(GL_TRIANGLE_STRIP, 0, 4); }
            glFinish(); t2 = now();
            GLenum e = glGetError(); if (e) LOG("GL error %x", e);
        }
        Out o{MAGIC, ACK, h.seq, 0, {h.t, t0, t1, t2}}; sendAll(&o, sizeof o);
    }
}

static void mainLoop() {
    setpriority(PRIO_PROCESS, 0, -10);
    initGl();
    int ls = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0); sockaddr_un a{}; a.sun_family = AF_UNIX; memcpy(a.sun_path + 1, "monitor", 7);
    if (bind(ls, (sockaddr*)&a, offsetof(sockaddr_un, sun_path) + 8) || listen(ls, 1)) LOG("bind: %s", strerror(errno));
    while (waitFd(ls)) {
        int c = accept4(ls, 0, 0, SOCK_CLOEXEC); if (c < 0) continue;
        LOG("PC connected");
        { std::lock_guard<std::mutex> l(sendMu); client = c; }
        if (es != EGL_NO_SURFACE) send4(HELLO, W, H, wantHz, wantDpi);
        serve(c);
        { std::lock_guard<std::mutex> l(sendMu); client = -1; }
        close(c); LOG("PC disconnected");
    }
}

extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Main_setSurface(JNIEnv* env, jclass, jobject s, jint w, jint h, jint hz, jint dpi) {
    static std::once_flag once;
    std::call_once(once, [] { wake = eventfd(0, EFD_CLOEXEC); std::thread(mainLoop).detach(); });
    std::unique_lock<std::mutex> l(mu);
    if (want) ANativeWindow_release(want);
    want = s ? ANativeWindow_fromSurface(env, s) : nullptr; wantW = w; wantH = h;
    if (s) { wantHz = hz; wantDpi = dpi; }
    uint64_t g = ++wantGen, one = 1; write(wake, &one, 8);
    // The old surface must not be touched once this callback returns
    if (!cv.wait_for(l, std::chrono::seconds(2), [&] { return doneGen >= g; })) LOG("surface change timed out");
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Main_touch(JNIEnv*, jclass, jint a, jint id, jfloat x, jfloat y) {
    uint32_t xi, yi; memcpy(&xi, &x, 4); memcpy(&yi, &y, 4); send4(TOUCH, a, id, xi, yi);
}
