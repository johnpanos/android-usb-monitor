#!/bin/sh
# Builds the host and runs it as a systemd user service. Undo with: install.sh --uninstall
set -e; cd "$(dirname "$0")"
data="${XDG_DATA_HOME:-$HOME/.local/share}"; bin="$HOME/.local/bin"; unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/monitor-host.service"
ext=android-usb-monitor@dev.monitor; list="org.gnome.shell enabled-extensions"
if [ "$1" = --uninstall ]; then
    systemctl --user disable --now monitor-host.service || true
    gnome-extensions disable "$ext" 2>/dev/null || true
    rm -rf "$bin/monitor-host" "$bin/monitor-pair" "$unit" "$data/gnome-shell/extensions/$ext" "$data/monitor-host"
    systemctl --user daemon-reload; exit
fi
cargo build --release
install -Dm755 -t "$bin" target/release/monitor-host target/release/monitor-pair
install -Dm644 monitor-host.service "$unit"
install -Dm644 -t "$data/gnome-shell/extensions/$ext" "extension/$ext/"*
on=$(gsettings get $list)
case "$on" in *"'$ext'"*) ;; *"[]") gsettings set $list "['$ext']" ;; *) gsettings set $list "${on%]}, '$ext']" ;; esac
systemctl --user daemon-reload
systemctl --user enable monitor-host.service
systemctl --user restart monitor-host.service
gnome-extensions info "$ext" > /dev/null 2>&1 || echo "Log out and back in once, so GNOME loads the extension that keeps windows on the device."
[ -w /dev/uinput ] || cat <<'M'
Pen pressure and tilt need access to /dev/uinput. To allow it for whoever is logged in at this PC:
  echo 'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/60-android-usb-monitor.rules
  sudo udevadm control --reload && sudo udevadm trigger /dev/uinput
M
