#!/bin/sh
# Turn on hourly updates for this user, using the program built in this folder.
# Undo with: systemctl --user disable --now angrysearch-update.timer
set -eu
here=$(cd "$(dirname "$0")" && pwd)
program=$(dirname "$here")/target/release/angrysearch-update
[ -x "$program" ] || { echo "not built yet: $program" >&2; exit 1; }
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
mkdir -p "$units"
sed "s|^ExecStart=[^ ]*|ExecStart=\"$program\"|" "$here/angrysearch-update.service" > "$units/angrysearch-update.service"
cp "$here/angrysearch-update.timer" "$units/"
systemctl --user daemon-reload
loginctl enable-linger
systemctl --user enable --now angrysearch-update.timer
systemctl --user list-timers angrysearch-update.timer
