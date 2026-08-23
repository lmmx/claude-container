#!/usr/bin/env bash
# Proves podman gives a genuinely isolated internal network.
# Run once, before building anything else. If this fails, stop.
set -uo pipefail

NET=caged-probe
IMG=alpine:3.20
FAIL=0

cleanup() { podman network rm -f "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT

podman network rm -f "$NET" >/dev/null 2>&1 || true
podman network create --internal "$NET" >/dev/null

echo "=== network config ==="
podman network inspect "$NET" | grep -i internal

echo
echo "=== route table inside the network ==="
podman run --rm --network "$NET" "$IMG" ip route || true

echo
echo "=== raw TCP to 1.1.1.1:443 (expect blocked) ==="
if podman run --rm --network "$NET" "$IMG" sh -c 'nc -w 4 -z 1.1.1.1 443' 2>/dev/null; then
  echo "FAIL: internal network has a route out"
  FAIL=1
else
  echo "ok: no route out"
fi

echo
echo "=== external DNS (expect blocked) ==="
if podman run --rm --network "$NET" "$IMG" \
     sh -c 'nslookup -timeout=4 example.com 1.1.1.1' >/dev/null 2>&1; then
  echo "FAIL: internal network can reach an external resolver"
  FAIL=1
else
  echo "ok: no external resolution"
fi

echo
if [ "$FAIL" -eq 0 ]; then
  echo "PASS - internal: true is honoured. Proceed."
else
  echo "STOP - fix the network first."
  echo "Fallback: podman network create --internal caged"
  echo "then mark it external in compose.locked.yml"
  exit 1
fi