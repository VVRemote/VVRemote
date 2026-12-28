#!/usr/bin/env bash
# Run from the workspace root. Only the two upstream libtest harnesses are
# reusable. Build the FFI test directly from this checkout in the workflow.
set -euo pipefail
cd "$(dirname "$0")/../../core/easytier-v2.7.2"
out="$PWD/../../.vv-et-tests"
features=websocket,aes-gcm,management,tcp-hole-punch,endpoint-discovery,upnp,wireguard,socks5,tun,extended-services,linux-netlink
build() {
  local crate="$1" binary
  shift
  binary=$(cargo test --locked --release --lib --no-run --message-format=json-render-diagnostics \
    -p "$crate" "$@" | jq -ers --arg crate "$crate" '
      [ .[] | select(.reason == "compiler-artifact" and .profile.test and
        .target.name == ($crate | gsub("-"; "_")) and .executable != null) | .executable ]
      | if length == 1 then .[0] else error("Expected one test harness") end')
  [[ "$binary" == "$PWD/target/release/deps/"* && -x "$binary" ]]
  install -m 755 "$binary" "$out/$crate"
}

valid() {
  [[ -f "$out/SHA256SUMS" && -x "$out/easytier" && -x "$out/easytier-core" ]] &&
    (cd "$out" && sha256sum easytier-core easytier | cmp -s - SHA256SUMS)
}
if ! valid; then
  mkdir -p "$out"
  build easytier-core
  build easytier --no-default-features --features "$features"
  (cd "$out" && sha256sum easytier-core easytier > SHA256SUMS)
fi
valid

# Cargo normally uses the package directory as cwd. Preserve that and the
# original test filters. Never accept an empty or partial selection.
run_suite() {
  local minimum="$1" log
  shift
  log=$(mktemp)
  "$@" | tee "$log"
  awk -v n="$minimum" '$1 == "test" && $2 == "result:" && $3 == "ok." && $4+0 >= n { ok=1 } END {exit !ok}' "$log"
}
(
  cd easytier-core
  run_suite 39 "$out/easytier-core" \
    peers::relay_permissions:: busy_producer_requeues relay_policy_skips_unneeded disabled_writer_interrupts \
    credential_client_reconnects unverified_reconnect_ disable_relay_data_ \
    streaming_only_shortens concurrent_tunnel_counters empty_peer_uses_relay \
    cleanup_preserves_pending concurrent_dials_emit_once noise_commit_after_admission \
    peers::conn::fec::tests:: peers::conn::peer_session:: --test-threads=2
)
(
  cd easytier
  run_suite 7 "$out/easytier" socket::udp::tests::runtime_udp_socket_ --test-threads=2
  test -c /dev/net/tun || sudo -n modprobe tun
  run_suite 1 sudo -n unshare --net --mount --pid --fork --mount-proc \
    "$out/easytier" --exact tests::three_node::config_patch_disable_relay_data_test
)
