"""A small program with a window, for window.js and screen/tests.rs. It prints where its things are, and what is done to them."""
import gi, sys; gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, Gdk, GLib
def say(*a): print(*a, flush=True)
w = Gtk.Window(title="Rubrica di prova"); b = Gtk.Box(orientation=1, spacing=8, margin=16); w.add(b)
e = Gtk.Entry(); s = Gtk.Button(label="Salva"); d = Gtk.DrawingArea(); d.set_size_request(300, 120); d.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK | Gdk.EventMask.SCROLL_MASK)
q = Gtk.Button(label="Finestra")
for x in (e, s, q, d): b.pack_start(x, False, False, 0)
def save(_): open("salvato.txt", "w").write(e.get_text()); say("salvato"); s.set_label("Salvato!")
s.connect("clicked", save)
def other(_): t = Gtk.Dialog(title="Seconda", transient_for=w); t.set_default_size(300, 160); t.show_all()
q.connect("clicked", other)
d.connect("button-press-event", lambda _, v: say("giu", v.button, int(v.x), int(v.y), "doppio" if v.type == Gdk.EventType._2BUTTON_PRESS else "") or True)
d.connect("button-release-event", lambda _, v: say("su", v.button, int(v.x), int(v.y)) or True)
d.connect("scroll-event", lambda _, v: say("rotella", v.direction.value_nick) or True)
w.connect("key-press-event", lambda _, v: say("tasto", Gdk.keyval_name(v.keyval), "ctrl" if v.state & Gdk.ModifierType.CONTROL_MASK else "") and False)
w.connect("delete-event", lambda *_: say("chiusa") or Gtk.main_quit())
def where():
    if w.is_active():
        for n, x in (("campo", e), ("salva", s), ("finestra", q), ("tela", d)):
            a = x.get_allocation(); o = w.get_window().get_origin(); say("dove", n, o.x + a.x + a.width // 2, o.y + a.y + a.height // 2)
        return False
    return True
w.show_all(); GLib.timeout_add(100, where); Gtk.main()
