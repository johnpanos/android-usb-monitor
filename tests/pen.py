"""Full-screen window on the newest virtual monitor that prints what it hears from a pen."""
import sys, gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, Gdk, GLib
def on(a):
    m = Gdk.Display.get_default().get_monitors(); m = [m.get_item(i) for i in range(m.get_n_items())]
    m = max((x for x in m if (x.get_connector() or "").startswith("Meta-")), key=lambda x: int(x.get_connector()[5:]))
    w = Gtk.ApplicationWindow(application=a, title="Pen test"); w.set_child(Gtk.Label(label="Testing pen input. This closes by itself.")); w.fullscreen_on_monitor(m)
    g = Gtk.GestureStylus(stylus_only=True) if Gtk.get_minor_version() >= 10 else Gtk.GestureStylus()
    def report(kind):
        def f(g, x, y):
            ax = lambda u: (lambda r: round(r[1], 2) if r[0] else None)(g.get_axis(u)); t = g.get_device_tool()
            print(kind, round(x / w.get_width(), 2), round(y / w.get_height(), 2), ax(Gdk.AxisUse.PRESSURE), ax(Gdk.AxisUse.XTILT), ax(Gdk.AxisUse.YTILT), t.get_tool_type().value_nick if t else "?", flush=True)
        return f
    for s in ("proximity", "down", "motion", "up"): g.connect(s, report(s))
    w.add_controller(g); w.present(); GLib.timeout_add(int(float(sys.argv[1]) * 1000), a.quit)
a = Gtk.Application(application_id="dev.monitor.pentest", flags=32); a.connect("activate", on); a.run([])
