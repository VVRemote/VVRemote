#!/usr/bin/env bash
set -euo pipefail
bundle="$(realpath "$1")"
deb=("$bundle"/deb/*.deb)
sudo apt-get -y --no-install-recommends install "${deb[0]}"
for exe in vv-remote vv-host-daemon vv-stage-worker; do
  bin="$(command -v "$exe")"
  "$bin" --version
  missing="$(ldd "$bin" | grep 'not found' || true)"
  test -z "$missing" || { echo "$missing"; exit 1; }
done
dpkg -L vv-remote | grep -F 'licenses/FFmpeg-licenses.txt'
# Start the installed workbench in a fresh user directory on the CI display.
home="$(mktemp -d)"
export HOME="$home" XDG_CONFIG_HOME="$home/.config" XDG_CACHE_HOME="$home/.cache" XDG_DATA_HOME="$home/.local/share"
export XDG_RUNTIME_DIR="$home/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
xvfb-run -a dbus-run-session -- bash -eu <<'EOF'
  vv-remote > "$HOME/start.log" 2>&1 &
  pid=$!
  for _ in {1..60}; do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    if xdotool search --onlyvisible --pid "$pid" --name ".+" >/dev/null 2>&1; then
      echo "Installed workbench opened a window"
      kill "$pid"
      wait "$pid" || true
      exit 0
    fi
    sleep 0.5
  done
  tail -30 "$HOME/start.log"
  exit 1
EOF
