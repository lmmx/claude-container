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
# Non-empty: the gate refuses to connect with no host key to check the far side against, so
# an empty file here would deny every case below for the wrong reason.
echo "example.com ssh-ed25519 AAAAC3Nzstub" >"$tmp/known_hosts"

pass=0
fail=0

# run <name> <expect: allow|deny> <command> [env assignments...]
run() {
    name=$1 expect=$2 cmd=$3
    shift 3
    # POLICY_OK first, so a case naming it later overrides this default: these cases are
    # about the decision, and a run whose policy arrived is the premise of asking.
    out=$(env GIT_GATEWAY_POLICY_OK=1 "$@" SSH_ORIGINAL_COMMAND="$cmd" "$policy" 2>&1) \
        && rc=0 || rc=$?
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
# A self-hosted remote names an absolute path on the far side, not owner/name, and the same
# normalization has to reach it: `--git-repo /srv/git/x.git` scopes a run to `/srv/git/x.git`.
run "absolute path scopes"        allow "git-upload-pack '/srv/git/x.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_REPOS="/srv/git/x.git"
run "absolute path is scoped out" deny  "git-upload-pack '/srv/git/other.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_REPOS="/srv/git/x.git"

# ---- the credential ----
run "missing key refused"         deny  "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_KEY=/nonexistent

# ---- the upstream ----
#
# The destination and the file its host key is checked against are policy fields like any
# other, and the gate has to be as unwilling to guess at them as it is about push. A
# `--git-upstream` run turns on every one of these at once, so each is asserted alone.

# `run` only reports allow or deny, and what leaves is the point here: these read the stub's
# recorded argv, so a destination or port that silently reverted to the default is a failure
# rather than a pass.
argv() {
    env GIT_GATEWAY_POLICY_OK=1 "$@" SSH_ORIGINAL_COMMAND="git-upload-pack '/a.git'" \
        "$policy" 2>/dev/null | sed -n 's/^SSH_ARGV: //p'
}

sent() {
    name=$1 want=$2
    shift 2
    got=$(argv "$@")
    case "$got" in
        *"$want"*) pass=$((pass + 1)) ;;
        *)
            fail=$((fail + 1))
            printf 'FAIL  %-46s (wanted %s)\n      SSH_ARGV: %s\n' "$name" "$want" "$got"
            ;;
    esac
}

sent "default upstream is github"    "git@github.com" GIT_GATEWAY_PUSH=0
sent "upstream is carried"           "umbrel@umbrel.local" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM=umbrel@umbrel.local
sent "port is carried as -p"         "-p 2222" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM=umbrel@umbrel.local GIT_GATEWAY_PORT=2222
sent "known_hosts is carried"        "UserKnownHostsFile=$tmp/known_hosts" GIT_GATEWAY_PUSH=0
# The absent port produces no argument at all, rather than an empty one that ssh reads as a
# missing value and refuses.
case "$(argv GIT_GATEWAY_PUSH=0)" in
    *"-p "*) fail=$((fail + 1)); printf 'FAIL  %s\n' "no port means no -p argument" ;;
    *) pass=$((pass + 1)) ;;
esac

# A mount that did not arrive presents as one of these two, and neither reaches ssh.
: >"$tmp/empty-known-hosts"
run "empty known_hosts refused"   deny  "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_KNOWN_HOSTS=$tmp/empty-known-hosts
run "missing known_hosts refused" deny  "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_KNOWN_HOSTS=/nonexistent
run "non-numeric port refused"    deny  "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_PORT="22 -o ProxyCommand=id"

# ssh reads a leading `-` as an option wherever it came from, so an upstream is checked for
# shape as well as the port. These are runner bugs rather than reachable from the workspace,
# and they stop rather than connecting somewhere the log would not name.
run "option-shaped upstream refused" deny "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM="-oProxyCommand=id"
run "upstream with a space refused"  deny "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM="u@h -oProxyCommand=id"
run "userless upstream refused"      deny "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM="@umbrel.local"
run "hostless upstream refused"      deny "git-upload-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_PUSH=0 GIT_GATEWAY_UPSTREAM="umbrel@"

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

# The upstream through the file rather than the environment, which is the path a run takes.
# Asserted on the argv, since a destination that fell back to github.com is still an allow.
printf 'GIT_GATEWAY_PUSH=0\nGIT_GATEWAY_UPSTREAM=umbrel@umbrel.local\nGIT_GATEWAY_PORT=2222\n' \
    >"$tmp/policy.upstream"
sent "file carries the upstream"     "umbrel@umbrel.local" \
    GIT_GATEWAY_POLICY="$tmp/policy.upstream"
sent "file carries the port"         "-p 2222" GIT_GATEWAY_POLICY="$tmp/policy.upstream"

# The failure this file exists to prevent: with no policy reachable at all, a push is refused
# and an unnamed repository is not silently permitted by an allowlist that evaluated empty.
run "no policy refuses push"      deny  "git-receive-pack '/lmmx/repo.git'" \
    GIT_GATEWAY_POLICY=/nonexistent

# ---- the entrypoint's half of the handoff ----
#
# The two halves agree on a file format that nothing else checks: the entrypoint writes it as
# pid 1 and the forced command reads it per request, and a disagreement between them is a
# policy that silently reads as absent. Run together, with the environment cleared the way
# sshd clears it, so the file is the only thing carrying the decision.
entry=$here/git-gateway-entrypoint
printf '#!/bin/sh\nexit 0\n' >"$tmp/bin/chown"
printf '#!/bin/sh\nexit 0\n' >"$tmp/bin/sshd-stub"
chmod +x "$tmp/bin/chown" "$tmp/bin/sshd-stub"
echo "pretend-key" >"$tmp/src-key"

PATH=$tmp/bin:$PATH GIT_GATEWAY_POLICY=$tmp/written.env GIT_GATEWAY_SSHD=$tmp/bin/sshd-stub \
    GIT_GATEWAY_KEY_SRC=$tmp/src-key GIT_GATEWAY_KEY=$tmp/copied-key \
    GIT_GATEWAY_PUSH=1 GIT_GATEWAY_REPOS="lmmx/repo" \
    sh "$entry"

# run() passes assignments through `env`, which leaves the rest of the environment in place;
# these two go through `env -i` instead, since the point is that nothing but the file speaks.
entry_run() {
    name=$1 expect=$2 cmd=$3 pol=${4:-$tmp/written.env}
    out=$(env -i PATH="$tmp/bin:/usr/bin:/bin" \
        GIT_GATEWAY_POLICY="$pol" GIT_GATEWAY_KEY="$tmp/copied-key" \
        GIT_GATEWAY_KNOWN_HOSTS="$tmp/known_hosts" \
        SSH_ORIGINAL_COMMAND="$cmd" sh "$policy" 2>&1) && rc=0 || rc=$?
    if { [ "$expect" = allow ] && [ "$rc" = 0 ]; } || { [ "$expect" = deny ] && [ "$rc" != 0 ]; }
    then
        pass=$((pass + 1))
        return
    fi
    fail=$((fail + 1))
    printf 'FAIL  %-46s (expected %s, rc=%s)\n      %s\n' "$name" "$expect" "$rc" "$out"
}

[ -r "$tmp/copied-key" ] && pass=$((pass + 1)) || {
    fail=$((fail + 1)); printf 'FAIL  %s\n' "the entrypoint leaves a readable credential"; }

# Every field git-policy reads through `policy` has to be a field the entrypoint writes: one
# the entrypoint omits is read from an environment sshd has already emptied, so it takes its
# compiled-in default no matter what the run asked for. Asserted as a set rather than one
# name at a time, so a field added to one half and not the other fails here.
for field in GIT_GATEWAY_POLICY_OK GIT_GATEWAY_PUSH GIT_GATEWAY_REPOS GIT_GATEWAY_UPSTREAM \
             GIT_GATEWAY_PORT GIT_GATEWAY_KNOWN_HOSTS; do
    if grep -q "^${field}=" "$tmp/written.env"; then
        pass=$((pass + 1))
    else
        fail=$((fail + 1))
        printf 'FAIL  %-46s (not written by the entrypoint)\n' "$field"
    fi
done
entry_run "written policy carries push"   allow "git-receive-pack 'lmmx/repo.git'"
entry_run "written policy scopes repos"   deny  "git-receive-pack 'lmmx/other.git'"

# The asymmetry this marker exists to remove. With no policy reachable, every other field
# defaults on its own: the push flag denies, and the repository list reads as "no allowlist
# configured" and would permit anything. A read of an unnamed repository is the case that
# would have been carried, so it is the one asserted.
entry_run "no policy carries nothing"     deny  "git-upload-pack 'lmmx/anything.git'" \
    /nonexistent
entry_run "no policy refuses a push too"  deny  "git-receive-pack 'lmmx/repo.git'" \
    /nonexistent

printf '\n%s passed, %s failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
