#!/usr/bin/env python3
"""Full-screen test content on the virtual monitor. Usage: testpattern.py scroll|type|still|flash|split [seconds]

flash shows one solid color per frame, so a picture with two colors in it is a torn one (see tests/tearing.sh).
split does the same with two colors, to check that test."""
import sys, time, gi
gi.require_version("Gtk", "4.0"); gi.require_version("PangoCairo", "1.0")
from gi.repository import Gtk, Gdk, GLib, Graphene, Pango, PangoCairo
import cairo
mode = sys.argv[1]; secs = float(sys.argv[2]) if len(sys.argv) > 2 else 10
LINES = open(__file__).read().splitlines() * 6
COL = [(.8,.65,.97),(.54,.71,.98),(.65,.89,.63),(.98,.7,.53),(.95,.55,.66),(.8,.84,.96)]
def page(w, h, k):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, int(w*k), int(h*k)); c = cairo.Context(s); c.scale(k, k)
    c.set_source_rgb(.118,.118,.18); c.paint(); l = PangoCairo.create_layout(c); l.set_font_description(Pango.FontDescription("Monospace 10"))
    for i in range(int(h // 18)): c.set_source_rgb(*COL[i % 6]); c.move_to(8, i*18); l.set_text(LINES[i % len(LINES)], -1); PangoCairo.show_layout(c, l)
    s.flush(); return Gdk.MemoryTexture.new(s.get_width(), s.get_height(), Gdk.MemoryFormat.B8G8R8A8_PREMULTIPLIED, GLib.Bytes.new(bytes(s.get_data())), s.get_stride())
class View(Gtk.Widget):
    tex = None; n = 0; key = None; t0 = None
    def do_snapshot(self, sn):
        w, h, k = self.get_width(), self.get_height(), self.get_native().get_surface().get_scale()
        if self.key != (w, h, k): self.tex = page(w, h, k); self.key = (w, h, k); print(f"window {w}x{h} scale {k}", flush=True)
        r = lambda x, y, a, b: Graphene.Rect().init(x, y, a, b)
        y = -((self.n * 4 / k) % h) if mode == "scroll" else 0
        if mode in ("flash", "split"):
            c = Gdk.RGBA(); c.red, c.green, c.blue, c.alpha = *[(.9 if self.n % 8 >> b & 1 else .1) for b in range(3)], 1; sn.append_color(c, r(0, 0, w, h))
            if mode == "split" and self.n % 5 == 0: c.red = 1 - c.red; sn.append_color(c, r(0, h * .6, w, h * .4))
            self.n += 1; return
        sn.append_texture(self.tex, r(0, y, w, h))
        if y: sn.append_texture(self.tex, r(0, y + h, w, h))
        if mode == "type":
            c = Gdk.RGBA(); c.parse("#f9e2af"); sn.append_color(c, r(8 + self.n // 2 % 40 * 8, 18 * 20, 8, 16))
        self.n += 1
def on(app):
    ms = Gdk.Display.get_default().get_monitors(); ms = [ms.get_item(i) for i in range(ms.get_n_items())]
    m = next((m for m in ms if (m.get_connector() or "").startswith("Meta") or "irtual" in (m.get_model() or "")), None)
    if not m: sys.exit(f"no virtual monitor among {[(m.get_connector(), m.get_model()) for m in ms]}")
    g = m.get_geometry(); print(f"monitor {m.get_connector()} {g.width}x{g.height} scale {m.get_scale()} @ {m.get_refresh_rate()/1000} Hz", flush=True)
    win = Gtk.ApplicationWindow(application=app); v = View(); win.set_child(v); win.fullscreen_on_monitor(m)
    if mode != "still": v.add_tick_callback(lambda w, c: (w.queue_draw(), True)[1])
    e = Gtk.GestureClick()
    e.connect("pressed", lambda g, n, x, y: print(f"{'touch' if g.get_current_event_device().get_source() == Gdk.InputSource.TOUCHSCREEN else 'click'} at {x:.1f},{y:.1f}", flush=True))
    win.add_controller(e); win.present()
    t = time.time(); GLib.timeout_add(int(secs * 1000), lambda: (print(f"drew {v.n/(time.time()-t):.0f} fps", flush=True), app.quit()))
a = Gtk.Application(application_id="dev.monitor.testpattern", flags=32); a.connect("activate", on); a.run([])
