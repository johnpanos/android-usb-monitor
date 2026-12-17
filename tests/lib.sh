# Sourced by the tests. Starts a hidden GNOME session with its own settings, files and D-Bus, so the real desktop is not touched.
# The session's own messages go away; results are written to the real output (3)
[ -n "$IN_SESSION" ] || IN_SESSION=1 exec dbus-run-session -- bash "$0" "$@" 3>&1 > /dev/null 2>&1
exec >&3 2>&1
R=$(cd "$(dirname "$0")/.." && pwd); export T=$(mktemp -d); HOST=$R/host/target/release/monitor-host; FAILED=0
export XDG_CONFIG_HOME=$T/cfg XDG_DATA_HOME=$T/data XDG_CACHE_HOME=$T/cache GSETTINGS_BACKEND=keyfile XDG_SESSION_TYPE=wayland; unset DISPLAY
mkdir -p "$T"/{cfg/glib-2.0/settings,data,cache}
cat > "$T/cfg/glib-2.0/settings/keyfile" <<K
[org/gnome/shell]
welcome-dialog-last-shown-version='999'
enabled-extensions=[$([ -n "$NO_EXTENSION" ] || echo "'android-usb-monitor@dev.monitor'")]
K
mkdir -p "$T/data/gnome-shell/extensions"; cp -r "$R"/host/extension/* "$T/data/gnome-shell/extensions/"
gnome-shell --headless --unsafe-mode --no-x11 --wayland-display="montest-$$" --virtual-monitor 1920x1080 > "$T/shell.log" 2>&1 &
trap 'trap "" TERM; kill $(jobs -p) 2>/dev/null; [ -n "$KEEP" ] && echo "logs: $T" || rm -rf "$T"' EXIT
export WAYLAND_DISPLAY="montest-$$"
ev() { gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1" 2>/dev/null | sed -E "s/^\(true, '\"?(.*[^\"])\"?'\)$/\1/; s/\\\\//g"; }
for _ in $(seq 60); do [ "$(ev 1)" = "(true, '1')" ] || [ "$(ev 1)" = 1 ] && break; sleep .5; done
ev "Main.overview.hide(); 1" > /dev/null
# wait for a condition: until_ok SECONDS COMMAND...
until_ok() { local n=$(($1 * 5)); shift; while ! "$@" > /dev/null 2>&1; do n=$((n - 1)); [ $n -gt 0 ] || return 1; sleep .2; done; }
check() { local what=$1; shift; if "$@"; then echo "PASS  $what"; else echo "FAIL  $what"; FAILED=1; fi; }
monitors() { ev "Main.layoutManager.monitors.map(m => m.width + 'x' + m.height).join(' ')"; }
has_device() { [ "$(monitors | wc -w)" = 2 ]; }
no_device() { [ "$(monitors | wc -w)" = 1 ]; }
shot() { gdbus call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot --method org.gnome.Shell.Screenshot.Screenshot false false "$1" > /dev/null; }
start_phone() {
    export ANDROID_ADB_SERVER_PORT=5999 PATTERN_FILE=$T/pattern MONITOR_PAIR=${MONITOR_PAIR-$R/tests/monitor-pair}
    mkfifo "$T/cmd"; python3 -u "$R/tools/fakephone.py" 9931 $PHONE_ARGS < "$T/cmd" > "$T/phone.log" 2>&1 & exec 7> "$T/cmd"
    touch "$T/plugged"; python3 "$R/tests/fakeadb.py" 2> "$T/adb.log" & sleep 1
}
# The lock file is per user, and the installed service may be running
start_host() { mkdir -p "$T/run"; ln -sf "/run/user/$(id -u)"/{pipewire-0,"$WAYLAND_DISPLAY"} "$T/run/"; XDG_RUNTIME_DIR=$T/run $HOST "$@" >> "$T/host.log" 2>&1 & HP=$!; }
phone() { echo "$*" >&7; }
finish() { [ $FAILED = 0 ] || { echo "--- host"; tail -25 "$T/host.log"; echo "--- phone"; tail -5 "$T/phone.log" 2>/dev/null; }; exit $FAILED; }
