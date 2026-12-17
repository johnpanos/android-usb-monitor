// Receives ASTC rectangles and draws them. Small changes go straight into the visible (front) buffer, which is the
// fastest way to the panel. Large ones would show half drawn (tearing), so they go through the display queue instead.
// A copy of the picture is kept in a texture, because each buffer in that queue holds an older one.
// After a surface change the PC resends everything.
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
#include <errno.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <atomic>
#include <condition_variable>
#include <mutex>
#include <thread>
#include <vector>
#include "boost.h"
#define LOG(...) __android_log_print(ANDROID_LOG_INFO, "monitor", __VA_ARGS__)

static const uint32_t MAGIC = 0x4e4f4d32;
enum { FRAME = 1, PING = 2, STATS = 3 };
enum { HELLO = 1, ACK = 2, PONG = 3, TOUCH = 4, LEAVE = 5, PEN = 6 };
static const uint32_t VERSION = 1;   // 1: understands STATS
struct Hdr { uint32_t magic, type, seq, len, w, h, bs, n; int64_t t; uint64_t r[3]; };
struct Out { uint32_t magic, type, a, b; int64_t q[6]; };
struct Rect { uint16_t x, y, w, h; uint32_t off, pad; };
static_assert(sizeof(Hdr) == 64 && sizeof(Out) == 64 && sizeof(Rect) == 16);

static std::mutex mu; static std::condition_variable cv;
static ANativeWindow* want; static int wantW, wantH, wantHz; static uint64_t wantGen, doneGen, served, queued;
static int wake = -1;
// What the PC is told, guarded by sendMu
static int W, H, hz, dpi; static bool paused, hasPen;
static std::atomic<bool> tearFree{true}; static int incoming = -1;   // incoming: guarded by mu
static JavaVM* vm; static jclass cls; static jmethodID onLink, onStats; static JNIEnv* renderEnv;
static void setLink(int s) { static int last = -1; if (s != last) renderEnv->CallStaticVoidMethod(cls, onLink, last = s); }
static std::mutex sendMu; static int client = -1;

static int64_t now() { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }
static void sendAll(const void* p, size_t n) {
    std::lock_guard<std::mutex> l(sendMu);
    if (client >= 0) send(client, p, n, MSG_NOSIGNAL);
}
static void send4(uint32_t type, uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
    uint32_t v[16] = {MAGIC, type, a, b, c, d}; sendAll(v, sizeof v);
}

// Needs sendMu. A size of 0x0 means nothing is showing.
static void helloLocked() {
    if (client < 0 || !dpi) return;
    uint32_t v[16] = {MAGIC, HELLO, 0, 0, (uint32_t)hz, (uint32_t)dpi, VERSION, hasPen};
    if (!paused) { v[2] = W; v[3] = H; }
    send(client, v, sizeof v, MSG_NOSIGNAL);
}
static void hello() { std::lock_guard<std::mutex> l(sendMu); helloLocked(); }

static EGLDisplay dpy; static EGLConfig cfg; static EGLContext ctx; static EGLSurface es = EGL_NO_SURFACE, pb;
static int newest = -1;   // when set, the copy is out of date and this texture holds the whole picture
static bool canFront, front; static int64_t lastBig; static GLuint fbo, fboTex; static GLuint prog, pbo[3], tex[2]; static uint8_t* map[3]; static bool mapped; static int tw[2], th[2], uRect, uSize;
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
    canFront = eglChooseConfig(dpy, ca, &cfg, 1, &n) && n;
    if (!canFront) { ca[1] &= ~EGL_MUTABLE_RENDER_BUFFER_BIT_KHR; eglChooseConfig(dpy, ca, &cfg, 1, &n); }
    EGLint xa[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_CONTEXT_PRIORITY_LEVEL_IMG, EGL_CONTEXT_PRIORITY_HIGH_IMG, EGL_NONE};
    ctx = eglCreateContext(dpy, cfg, 0, xa);
    EGLint pa[] = {EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE}; pb = eglCreatePbufferSurface(dpy, cfg, pa);
    eglMakeCurrent(dpy, pb, pb, ctx);
    auto bufStorage = (PFNGLBUFFERSTORAGEEXTPROC)eglGetProcAddress("glBufferStorageEXT");
    glGenBuffers(3, pbo);
    for (int i = 0; i < 3 && bufStorage; i++) { glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[i]);
        GLbitfield f = GL_MAP_WRITE_BIT | GL_MAP_PERSISTENT_BIT_EXT | GL_MAP_COHERENT_BIT_EXT;
        bufStorage(GL_PIXEL_UNPACK_BUFFER, CAP, 0, f); map[i] = (uint8_t*)glMapBufferRange(GL_PIXEL_UNPACK_BUFFER, 0, CAP, f); }
    // Not every driver can share a buffer like this. Ordinary memory costs one more copy.
    mapped = map[0] && map[1] && map[2]; glBindBuffer(GL_PIXEL_UNPACK_BUFFER, 0);
    if (!mapped) for (auto& m : map) m = (uint8_t*)malloc(CAP);
    while (glGetError()) {}
    prog = glCreateProgram();
    glAttachShader(prog, sh(GL_VERTEX_SHADER, "#version 310 es\nuniform vec4 r;uniform vec2 s;void main(){"
        "vec2 p=(r.xy+r.zw*vec2(gl_VertexID&1,gl_VertexID>>1))/s;gl_Position=vec4(p.x*2.-1.,1.-p.y*2.,0,1);}"));
    glAttachShader(prog, sh(GL_FRAGMENT_SHADER, "#version 310 es\nprecision highp float;precision highp int;uniform highp sampler2D t;uniform vec2 s;out vec4 o;"
        "void main(){o=vec4(texelFetch(t,ivec2(gl_FragCoord.x,s.y-gl_FragCoord.y),0).rgb,1);}"));
    glLinkProgram(prog); glUseProgram(prog); uRect = glGetUniformLocation(prog, "r"); uSize = glGetUniformLocation(prog, "s");
    GLuint vao; glGenVertexArrays(1, &vao); glBindVertexArray(vao);
    LOG("GL: %s, shared upload buffer %s, err %x", glGetString(GL_RENDERER), mapped ? "on" : "off", glGetError());
}

// Draws one rectangle of the current texture
static void quad(GLuint target, int x, int y, int w, int h) { glBindFramebuffer(GL_DRAW_FRAMEBUFFER, target); glUniform4f(uRect, x, y, w, h); glDrawArrays(GL_TRIANGLE_STRIP, 0, 4); }

// Shows the copy, or the current texture, through the display queue. With toFront, the buffer shown stays the one that is drawn into.
static void showCopy(bool toFront, bool texture = false) {
    if (canFront) eglSurfaceAttrib(dpy, es, EGL_RENDER_BUFFER, toFront ? EGL_SINGLE_BUFFER : EGL_BACK_BUFFER);
    if (front) {   // leaving: the switch happens at a swap, and only then is there a separate buffer to draw into
        eglSurfaceAttrib(dpy, es, EGL_FRONT_BUFFER_AUTO_REFRESH_ANDROID, EGL_FALSE); eglSwapBuffers(dpy, es);
    }
    if (texture) quad(0, 0, 0, W, H);
    else {
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0); glBindFramebuffer(GL_READ_FRAMEBUFFER, fbo);
        glBlitFramebuffer(0, 0, W, H, 0, 0, W, H, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    }
    eglSwapBuffers(dpy, es);
    EGLint rb = 0; if (canFront) eglQueryContext(dpy, ctx, EGL_RENDER_BUFFER, &rb);
    front = rb == EGL_SINGLE_BUFFER;
    if (front) eglSurfaceAttrib(dpy, es, EGL_FRONT_BUFFER_AUTO_REFRESH_ANDROID, EGL_TRUE);
}

// Applies a surface change requested by the UI thread. Runs on the render thread.
static void applySurface() {
    ANativeWindow* w;
    {
        std::lock_guard<std::mutex> l(mu);
        if (doneGen == wantGen) return;
        eglMakeCurrent(dpy, pb, pb, ctx);
        if (es != EGL_NO_SURFACE) { eglDestroySurface(dpy, es); es = EGL_NO_SURFACE; }
        w = want; want = nullptr;
        { std::lock_guard<std::mutex> s(sendMu); W = wantW; H = wantH; if (w) hz = wantHz; }
        if (w) {
            es = eglCreateWindowSurface(dpy, cfg, w, 0); ANativeWindow_release(w);
            eglMakeCurrent(dpy, es, es, ctx);
            eglSwapInterval(dpy, 0);             // a newer picture replaces a waiting one
            glDeleteTextures(1, &fboTex); glGenTextures(1, &fboTex); glBindTexture(GL_TEXTURE_2D, fboTex); glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, W, H);
            if (!fbo) glGenFramebuffers(1, &fbo);
            glBindFramebuffer(GL_FRAMEBUFFER, fbo); glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, fboTex, 0);
            glViewport(0, 0, W, H); glClearColor(0, 0, 0, 1); glClear(GL_COLOR_BUFFER_BIT);
            front = false; lastBig = 0; newest = -1; showCopy(canFront);
            LOG("surface %dx%d %d Hz, front buffer %s, err %x", W, H, hz, front ? "on" : "off", eglGetError());
        }
        doneGen = wantGen;
    }
    cv.notify_all();
    hello();
}
// Waits until fd is readable, applying surface changes meanwhile
static bool waitFd(int fd) {
    for (;;) {
        applySurface();
        pollfd p[2] = {{fd, POLLIN, 0}, {wake, POLLIN, 0}};
        if (poll(p, 2, -1) < 0 && errno != EINTR) return false;
        if (p[1].revents) { uint64_t v; read(wake, &v, 8); if (fd < 0) return true; continue; }
        if (p[0].revents) return true;
    }
}
static bool rd(int fd, void* p, size_t n) {
    for (uint8_t* b = (uint8_t*)p; n;) { ssize_t r = recv(fd, b, n, 0); if (r <= 0) { if (r < 0 && errno == EINTR) continue; return false; } b += r; n -= r; }
    return true;
}

static Boost boost;
static constexpr uint32_t MOTION = 64 << 10;   // a frame this large means the picture is moving

static void serve(int fd) {
    std::vector<Rect> rects; uint32_t f = 0;
    for (;;) {
        Hdr h;
        if (!waitFd(fd) || !rd(fd, &h, sizeof h) || h.magic != MAGIC) return;
        if (h.type == PING) { Out o{MAGIC, PONG, 0, 0, {h.t, now()}}; sendAll(&o, sizeof o); continue; }
        if (h.type == STATS) { renderEnv->CallStaticVoidMethod(cls, onStats, (jint)h.h, (jint)h.w); continue; }
        if (h.type != FRAME || h.len > CAP || h.n > 65536) return;
        if (h.len > MOTION) boost.poke();
        int64_t t0 = now(); int b = f++ % 3, k = h.bs == 6;
        rects.resize(h.n);
        if (!rd(fd, rects.data(), h.n * sizeof(Rect)) || !rd(fd, map[b], h.len)) return;
        int64_t t1 = now(), t2 = 0;
        applySurface();
        if (es != EGL_NO_SURFACE && (int)h.w == W && (int)h.h == H) {   // frames for an old size are dropped
            // A whole picture goes to the screen straight from its texture. The copy catches up when a partial one follows.
            bool whole = h.n == 1 && !rects[0].x && !rects[0].y && rects[0].w >= W && rects[0].h >= H;
            glUniform2f(uSize, W, H);
            if (!whole && newest >= 0) { glBindTexture(GL_TEXTURE_2D, tex[newest]); quad(fbo, 0, 0, W, H); newest = -1; }
            int px = h.bs * 8, w = (W + px - 1) / px * px, hh = (H + px - 1) / px * px;
            if (tw[k] != w || th[k] != hh) {
                glDeleteTextures(1, &tex[k]); glGenTextures(1, &tex[k]); glBindTexture(GL_TEXTURE_2D, tex[k]);
                glTexStorage2D(GL_TEXTURE_2D, 1, FMT[k], w, hh); tw[k] = w; th[k] = hh;
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST); glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            }
            glBindTexture(GL_TEXTURE_2D, tex[k]); glBindBuffer(GL_PIXEL_UNPACK_BUFFER, mapped ? pbo[b] : 0);
            for (auto& r : rects) glCompressedTexSubImage2D(GL_TEXTURE_2D, 0, r.x, r.y, r.w, r.h, FMT[k], r.w / h.bs * (r.h / h.bs) * 16, mapped ? (void*)(uintptr_t)r.off : map[b] + r.off);
            auto draw = [&](GLuint target) { for (auto& r : rects) quad(target, r.x, r.y, r.w, r.h); };
            if (whole) newest = k; else draw(fbo);
            // Sharpening (t == 0) changes no shapes, so it cannot tear visibly
            int64_t area = 0; for (auto& r : rects) area += r.w * r.h;
            if (h.t && area * 8 > (int64_t)W * H) lastBig = t1;
            bool direct = canFront && (!tearFree || t1 - lastBig > 100000000);   // no switching back and forth during motion
            if (direct && front) draw(0); else showCopy(direct, whole);
            glFinish(); t2 = now(); setLink(2);
            GLenum e = glGetError(); if (e) LOG("GL error %x", e);
        }
        Out o{MAGIC, ACK, h.seq, 0, {h.t, t0, t1, t2}}; sendAll(&o, sizeof o);
    }
}

static void mainLoop() {
    setpriority(PRIO_PROCESS, 0, -10);
    vm->AttachCurrentThread(&renderEnv, nullptr);
    initGl();
    for (;;) {
        int c; { std::lock_guard<std::mutex> l(mu); c = incoming; incoming = -1; }
        if (c < 0) { waitFd(-1); continue; }
        LOG("PC connected"); setLink(1);
        { std::lock_guard<std::mutex> l(sendMu); client = c; helloLocked(); }
        serve(c);
        { std::lock_guard<std::mutex> l(sendMu); client = -1; }
        setLink(0); LOG("PC disconnected");
        { std::lock_guard<std::mutex> l(mu); close(c); served++; } cv.notify_all();
    }
}
static void startOnce() {
    static std::once_flag once;
    std::call_once(once, [] { wake = eventfd(0, EFD_CLOEXEC); boost.start(); std::thread(mainLoop).detach(); });
}

extern "C" JNIEXPORT jint JNICALL JNI_OnLoad(JavaVM* v, void*) {
    vm = v; JNIEnv* env; v->GetEnv((void**)&env, JNI_VERSION_1_6);
    cls = (jclass)env->NewGlobalRef(env->FindClass("dev/monitor/app/Native"));
    onLink = env->GetStaticMethodID(cls, "onLink", "(I)V"); onStats = env->GetStaticMethodID(cls, "onStats", "(II)V");
    return JNI_VERSION_1_6;
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_setSurface(JNIEnv* env, jobject, jobject s, jint w, jint h, jint rate) {
    startOnce();
    std::unique_lock<std::mutex> l(mu);
    if (want) ANativeWindow_release(want);
    want = s ? ANativeWindow_fromSurface(env, s) : nullptr; wantW = w; wantH = h; wantHz = rate;
    uint64_t g = ++wantGen, one = 1; write(wake, &one, 8);
    // The old surface must not be touched once this callback returns
    if (!cv.wait_for(l, std::chrono::seconds(2), [&] { return doneGen >= g; })) LOG("surface change timed out");
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_configure(JNIEnv*, jobject, jint d, jboolean p, jboolean pen, jboolean noTear) {
    std::lock_guard<std::mutex> l(sendMu);
    tearFree = noTear; if (dpi == d && paused == p && hasPen == pen) return;
    dpi = d; paused = p; hasPen = pen; helloLocked();
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_serve(JNIEnv*, jobject, jint fd) {
    startOnce();
    { std::lock_guard<std::mutex> l(sendMu); if (client >= 0) shutdown(client, SHUT_RDWR); }   // the newest connection wins
    std::unique_lock<std::mutex> l(mu);
    if (incoming >= 0) { close(incoming); served++; }
    incoming = fd; uint64_t id = ++queued, one = 1; write(wake, &one, 8);
    cv.wait(l, [&] { return served >= id; });
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_pen(JNIEnv*, jobject, jint flags, jfloat x, jfloat y, jfloat p, jfloat tx, jfloat ty) {
    boost.poke();
    uint32_t v[16] = {MAGIC, PEN, (uint32_t)flags}; float f[] = {x, y, p, tx, ty}; memcpy(v + 3, f, sizeof f); sendAll(v, sizeof v);
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_touch(JNIEnv*, jobject, jint a, jint id, jfloat x, jfloat y) {
    boost.poke();
    uint32_t xi, yi; memcpy(&xi, &x, 4); memcpy(&yi, &y, 4); send4(TOUCH, a, id, xi, yi);
}
extern "C" JNIEXPORT void JNICALL Java_dev_monitor_app_Native_leave(JNIEnv*, jobject) { send4(LEAVE, 0, 0, 0, 0); }
