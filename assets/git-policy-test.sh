#!/bin/sh
# Exercises assets/git-policy without an sshd, a key or a network.
#
# The policy is a pure function from SSH_ORIGINAL_COMMAND and the policy environment to a
# decision, so it is testable as one: GIT_GATEWAY_UPSTREAM is pointed at a stub `ssh` on
# PATH which prints its argv and exits, turning "what would have gone out" into an
# assertion.

set -eu

here=$(cd "$(dirname "$0")" && pwd)
policy=$here/git-policy
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# A stub `ssh` that records rather than connects.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/ssh" <<'STUB'
#!/bin/sh
echo "SSH_ARGV: $*"
STUB
chmod +x "$tmp/bin/ssh"
PATH=$tmp/bin:$PATH
export PATH

# A readable stand-in for the mounted credential.
echo "not-a-real-key" >"$tmp/key"
export GIT_GATEWAY_KEY=$tmp/key
export GIT_GATEWAY_KNOWN_HOSTS=$tmp/known_hosts
: >"$tmp/known_hosts"

pass=0
fail=0

# run <name> <expect: allow|deny> <command> [env assignments...]
run() {
    name=$1 expect=$2 cmd=$3
    shift 3
    out=$(env "$@" SSH_ORIGINAL_COMMAND="$cmd" "$policy" 2>&1) && rc=0 || rc=$?
    if [ "$expect" = allow ]; then
        if [ "$rc" = 0 ] && echo "$out" | grep -q '^SSH_ARGV:'; then
            pass=$((pass + 1))
            return
        fi
    else
        if [ "$rc" != 0 ] && ! echo "$out" | grep -q '^SSH_ARGV:'; then
            pass=$((pass + 1))
            return
        fi
    fi
    fail=$((fail + 1))
    printf 'FAIL  %-46s (expected %s, rc=%s)\n      %s\n' "$name" "$expect" "$rc" "$out"
}

# ---- the two operations ----
run "fetch is carried"            allow "git-upload-pack '/lmmx/repo.git'"    GIT_GATEWAY_PUSH=0
run "archive is carried as read"  allow "git-upload-archive '/lmmx/repo.git'" GIT_GATEWAY_PUSH=0
run "push refused by default"     deny  "git-receive-pack '/lmmx/repo.git'"   GIT_GATEWAY_PUSH=0
run "push carried when enabled"   allow "git-receive-pack '/lmmx/repo.git'"   GIT_GATEWAY_PUSH=1

# ---- anything that is not git ----
run "interactive shell refused"   deny  ""                                    GIT_GATEWAY_PUSH=1
run "arbitrary command refused"   deny  "id"                                  GIT_GATEWAY_PUSH=1
run "lookalike op refused"        deny  "git-upload-pack-evil '/a.git'"       GIT_GATEWAY_PUSH=1
run "scp refused"                 deny  "scp -f /etc/passwd"                  GIT_GATEWAY_PUSH=1

# ---- injection attempts ----
run "trailing command refused"    deny  "git-upload-pack '/a.git'; id"        GIT_GATEWAY_PUSH=1
run "second argument refused"     deny  "git-upload-pack '/a.git' '/b.git'"   GIT_GATEWAY_PUSH=1
run "quote break refused"         deny  "git-upload-pack '/a.git' ; rm -rf '/'" GIT_GATEWAY_PUSH=1
run "backtick refused"            deny  "git-upload-pack '/a\`id\`.git'"      GIT_GATEWAY_PUSH=1
run "dollar refused"              deny  "git-upload-pack '/a\$(id).git'"      GIT_GATEWAY_PUSH=1
run "newline refused"             deny  "git-upload-pack '/a
id'"                                                                          GIT_GATEWAY_PUSH=1
run "unquoted path refused"       deny  "git-upload-pack /a.git"              GIT_GATEWAY_PUSH=1
run "traversal refused"           deny  "git-upload-pack '/../../etc.git'"    GIT_GATEWAY_PUSH=1
run "empty path refused"          deny  "git-upload-pack ''"                  GIT_GATEWAY_PUSH=1

# ---- repository scoping ----
run "named repo permitted"        allow "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_REPOS="lmmx/repo"
run "other repo refused"          deny  "git-upload-pack '/lmmx/secret.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_REPOS="lmmx/repo"
run "scope survives spelling"     allow "git-upload-pack 'lmmx/repo'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_REPOS="/lmmx/repo.git"

# ---- the credential ----
run "missing key refused"         deny  "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_KEY=/nonexistent

# ---- the policy file ----
#
# The cases above drive the environment, which is the fallback. In the sidecar the
# environment is empty by the time this runs -- sshd builds a session one rather than passing
# its own -- so the file is the path that actually decides, and it is asserted with the
# environment unset the way the forced command finds it.
printf 'GIT_GATEWAY_PUSH=1\nGIT_GATEWAY_REPOS=lmmx/repo\n' >"$tmp/policy.push"
printf 'GIT_GATEWAY_PUSH=0\nGIT_GATEWAY_REPOS=lmmx/repo\n' >"$tmp/policy.read"

run "file carries push"           allow "git-receive-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_POLICY="$tmp/policy.push"
run "file refuses push"           deny  "git-receive-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_POLICY="$tmp/policy.read"
run "file scopes repositories"    deny  "git-upload-pack '/lmmx/secret.git'" \
    GIT_GATEWAY_POLICY="$tmp/policy.read"
run "file permits its repository" allow "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_POLICY="$tmp/policy.read"

# The failure this file exists to prevent: with no policy reachable at all, a push is refused
# and an unnamed repository is not silently permitted by an allowlist that evaluated empty.
run "no policy refuses push"      deny  "git-receive-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_POLICY=/nonexistent

printf '\n%s passed, %s failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
