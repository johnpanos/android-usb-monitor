#!/usr/bin/env python3
"""A plain test window. Usage: window.py TITLE [fullscreen]   (fullscreen: the app itself picks the device's monitor)"""
import sys, gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, Gdk
def on(a):
    w = Gtk.ApplicationWindow(application=a, title=sys.argv[1], default_width=400, default_height=300)
    if sys.argv[2:]:
        m = Gdk.Display.get_default().get_monitors(); m = [m.get_item(i) for i in range(m.get_n_items())]
        w.fullscreen_on_monitor(next(x for x in m if x.get_geometry().x > 0))
    w.present()
a = Gtk.Application(application_id="dev.monitor.test", flags=32); a.connect("activate", on); a.run([])
