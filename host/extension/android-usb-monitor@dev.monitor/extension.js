// GNOME moves a window to the main monitor when its own monitor changes or goes away, unless the user put it there.
// This remembers which windows were on a virtual monitor and puts them back.
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

// Some windows move only after their app has answered the size change
const CHECK_MS = 250;

export default class extends Extension {
    enable() {
        this._home = new Map();       // window -> connector of the virtual monitor it belongs on
        this._known = new Set();      // virtual monitors present after the last change
        this._manager = global.backend.get_monitor_manager();
        // GNOME moves windows first and reports the change afterwards. Waiting for idle keeps those moves out of the record.
        const later = () => { this._idle ||= GLib.idle_add(GLib.PRIORITY_DEFAULT, () => { this._idle = 0; this._settling ? this._restore() : this._record(); return GLib.SOURCE_REMOVE; }); };
        global.display.connectObject('window-entered-monitor', later, 'window-left-monitor', later, this);
        this._manager.connectObject('monitors-changed', () => {
            const virtual = this._virtual();
            this._fresh = [...virtual.keys()].find(c => !this._known.has(c)) ?? this._fresh;
            this._known = new Set(virtual.keys());
            if (this._settling) GLib.source_remove(this._settling);
            let checks = 0;
            this._settling = GLib.timeout_add(GLib.PRIORITY_DEFAULT, CHECK_MS, () => {
                // Forget nothing while a window is still on its way
                if (this._restore(true) ? checks < 20 : checks < 3) { checks++; return GLib.SOURCE_CONTINUE; }
                this._settling = 0; this._fresh = null; this._record(); return GLib.SOURCE_REMOVE;
            });
            this._restore();
        }, this);
        this._record();
    }

    disable() {
        global.display.disconnectObject(this);
        this._manager.disconnectObject(this);
        if (this._idle) GLib.source_remove(this._idle);
        if (this._settling) GLib.source_remove(this._settling);
        this._idle = this._settling = 0;
        this._home = this._known = this._manager = null;
    }

    /** Virtual monitors: connector -> index. Windows on the main monitor need no help. */
    _virtual() {
        const found = new Map(), primary = global.display.get_primary_monitor();
        for (const l of this._manager.get_logical_monitors()) {
            const c = l.get_monitors()[0]?.get_connector();
            if (c?.startsWith('Meta-') && l.get_number() !== primary) found.set(c, l.get_number());
        }
        return found;
    }

    _windows() { return global.get_window_actors().map(a => a.meta_window).filter(w => !w.is_override_redirect()); }

    _record() {
        const virtual = this._virtual(), names = new Map([...virtual].map(([c, i]) => [i, c])), next = new Map();
        for (const w of this._windows()) {
            const before = this._home.get(w), now = names.get(w.get_monitor());
            // A window whose monitor is gone is only waiting on another one
            if (now) next.set(w, now);
            else if (before && !virtual.has(before)) next.set(w, before);
        }
        this._home = next;
        this._known = new Set(virtual.keys());
    }

    /** Returns whether a window had to be moved. */
    _restore(insist = false) {
        let moved = false;
        const virtual = this._virtual();
        for (const w of this._windows()) {
            const home = this._home.get(w);
            // A monitor that was removed comes back under another name
            if (home && !virtual.has(home) && this._fresh && virtual.has(this._fresh)) this._home.set(w, this._fresh);
            const to = virtual.get(this._home.get(w));
            if (to !== undefined && w.get_monitor() !== to) {
                // GNOME can ignore the move while a window is fullscreen
                const full = insist && w.is_fullscreen();
                if (full) w.unmake_fullscreen();
                w.move_to_monitor(to);
                if (full) w.make_fullscreen();
                moved = true;
            }
        }
        return moved;
    }
}
