#!/usr/bin/env bash
set -euo pipefail

screepy --version
test -e /usr/share/man/man1/screepy.1.gz
test -e /usr/share/man/man1/screepy-open.1.gz
test -e /usr/share/bash-completion/completions/screepy
test -e /usr/share/fish/vendor_completions.d/screepy.fish
ls /usr/share/zsh/*/_screepy
grep -q "^ExecStart=/usr/bin/screepy daemon$" /usr/lib/systemd/user/screepy.service
grep -q "^Exec=/usr/bin/screepy daemon$" /usr/share/applications/screepy.desktop
grep -q "^X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2$" /usr/share/applications/screepy.desktop
grep -q "^X-KDE-GlobalShortcutType=Service$" /usr/share/applications/screepy.desktop
test "$(grep -c "^X-KDE-Shortcuts=" /usr/share/applications/screepy.desktop)" -eq 8

export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman

pids=()
finish() {
  status=$?
  if [ "$status" -ne 0 ]; then
    ls -la "$XDG_RUNTIME_DIR"
    for log in "$XDG_RUNTIME_DIR"/*.log; do
      echo "== $log"
      cat "$log"
    done
  fi
  kill "${pids[@]}" 2>/dev/null || true
}
trap finish EXIT

sway -c /dev/null >"$XDG_RUNTIME_DIR/sway.log" 2>&1 &
pids+=($!)
socket=
for _ in $(seq 100); do
  socket=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -printf '%f\n' | head -n 1)
  [ -n "$socket" ] && break
  sleep 0.1
done
test -n "$socket"
export WAYLAND_DISPLAY=$socket

screepy daemon >"$XDG_RUNTIME_DIR/screepy.log" 2>&1 &
pids+=($!)
sleep 2
screepy screen
sleep 2
ls "$HOME"/Pictures/Screenshots/*.png
