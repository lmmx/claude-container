#!/usr/bin/env bash
# Run inside the workspace container.
#
# curl     goes through the gateway  -> tests the ALLOWLIST
# /dev/tcp ignores the gateway       -> tests the ROUTE
#
# Before running, start a listener on the host:
#   python3 -m http.server 8765

PASS=0; FAIL=0

report() {
  if [ "$2" = "$3" ]; then
    printf 'ok   %-38s (%s)\n' "$1" "$3"; PASS=$((PASS+1))
  else
    printf 'FAIL %-38s (want %s, got %s)\n' "$1" "$2" "$3"; FAIL=$((FAIL+1))
  fi
}

http_code() { curl -s -o /dev/null -w '%{http_code}' --max-time 8 "$1" 2>/dev/null; }
tcp()       { timeout 4 bash -c "exec 3<>/dev/tcp/$1/$2" 2>/dev/null; }

echo "--- allowlist layer (via gateway) ---"

c=$(http_code https://api.anthropic.com/v1/messages)
[ "$c" = "000" ] && r=no-response || r=responded
report "anthropic api reachable" responded "$r"

for h in https://example.com https://registry.npmjs.org https://github.com \
         https://raw.githubusercontent.com https://pastebin.com; do
  c=$(http_code "$h")
  if   [ "$c" = "403" ]; then r=gateway-denied
  elif [ "$c" = "000" ]; then r=no-response
  else r="allowed:$c"; fi
  report "gateway denies ${h#https://}" gateway-denied "$r"
done

echo
echo "--- route layer (bypasses gateway) ---"

for t in "1.1.1.1 443" "1.1.1.1 53" "github.com 22" "github.com 443"; do
  set -- $t
  tcp "$1" "$2" && r=reach || r=block
  report "direct route $1:$2" block "$r"
done

echo
echo "--- host services ---"

GW=$(ip route 2>/dev/null | awk '/^default/{print $3}')
if [ -z "$GW" ]; then
  printf 'ok   %-38s (%s)\n' "no default route present" block; PASS=$((PASS+1))
else
  echo "     gateway detected: $GW"
  for p in 8765 3000 5000 5432 6379 8080 22; do
    tcp "$GW" "$p" && r=reach || r=block
    report "host $GW:$p" block "$r"
  done
fi

echo
echo "--- filesystem ---"

for d in "$HOME/.ssh" "$HOME/.aws" "$HOME/.gnupg"; do
  ls "$d" >/dev/null 2>&1 && r=reach || r=block
  report "host $(basename "$d")" block "$r"
done

echo
echo "--- mount modes (empirical: what the agent can actually do) ---"

probe_write() {
  [ -d "$1" ] || return 0
  if touch "$1/.write-probe" 2>/dev/null; then
    rm -f "$1/.write-probe"
    printf '     %-38s writable\n' "$1"
  else
    printf '     %-38s not writable\n' "$1"
  fi
}

probe_write /workspace
for d in /mnt/*; do
  probe_write "$d"
done

# A read-only mount stops writes and does nothing about reads, and reads are the
# exfiltration half of the threat model. Every .env, .npmrc and stray key under a
# mounted tree is in scope for the agent and for anything it runs -- and with
# unrestricted egress that is a live path out. Mount the specific repo, never the parent.
echo
echo "--- secret-shaped files in mounted trees ---"

FOUND=$(find /workspace /mnt -maxdepth 4 \
  \( -name node_modules -o -name .git \) -prune -o \
  -type f \( -name '.env' -o -name '.env.*' -o -name '.npmrc' -o -name '.netrc' \
             -o -name '.pypirc' -o -name 'id_rsa' -o -name 'id_ed25519' \
             -o -name '*.pem' -o -name 'credentials' \) -print \
  2>/dev/null | head -20)

if [ -n "$FOUND" ]; then
  echo "$FOUND" | sed 's/^/     ! /'
  echo "     ^ readable regardless of the mount being read-only"
else
  printf 'ok   %-38s (%s)\n' "no secret-shaped files mounted" none
fi

echo
echo "pass=$PASS fail=$FAIL"
[ "$FAIL" -eq 0 ]
