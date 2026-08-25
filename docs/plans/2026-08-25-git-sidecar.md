# 2026-08-25: The Git Sidecar

Implements the mechanism recorded in `2026-08-24-git-teleport-sessions.md:56-66`, with one
substitution: SSH rather than smart-HTTP as the transport. The substitution is argued
below rather than assumed.

## The problem being solved

Tier 3 of that journal's table — private read and push — needs a credential. Putting one in
the workspace container is what `--git-credentials` did in an abandoned branch of this work,
and it is the posture the journal rejects: a token the agent can read, next to a tunnel the
agent can use, with squid recording only that a tunnel existed.

The sidecar inverts that. The credential lives in a container the agent cannot enter and
cannot reconfigure, exactly as the squid gateway's rules do.

## Why SSH rather than smart-HTTP

The journal specifies a sidecar that terminates TLS in order to read git's smart-HTTP
service name. That works, and it carries a cost the journal names elsewhere: terminating
TLS means a CA the container must trust, which is the reason SSL-bump was rejected at
`2026-08-24-git-teleport-sessions.md:69-72`.

Git over SSH exposes the same information with no CA anywhere in the design. The client
sends the operation as the SSH exec request:

```
git-upload-pack '/lmmx/repo.git'     # fetch, clone
git-receive-pack '/lmmx/repo.git'    # push
```

A sidecar that terminates SSH reads that string directly — the operation and the repository
path, in the clear, as the legitimate endpoint of the connection rather than as a
man-in-the-middle. Fetch/push discrimination and per-repository scoping both fall out of one
string.

The workspace-to-sidecar hop is authenticated with a throwaway key generated per run, whose
only reachable peer is a container on `caged`. The real credential is never on that hop.

Cost, unchanged from the journal: a new component, covering git alone — not `gh`, not the
GitHub API, not `--teleport`.

## Shape

```
                        Internet
                            ▲
                            │
              ┌─────────────┴─────────────┐
              │                           │
         ┌────┴────┐              ┌───────┴───────┐
         │  proxy  │              │  git-gateway  │   holds the real key
         └────▲────┘              └───────▲───────┘
              │                           │
              └───────────┬───────────────┘
                          │
                 ┌────────┴────────┐
                 │      caged      │   internal: true
                 │   Claude Code   │   holds a throwaway key
                 └─────────────────┘
```

`git-gateway` sits on `caged` and `egress`, the same position as the proxy, for the same
reason: it is a path out that the thing being contained cannot rewrite.

## Mechanism

The sidecar runs `sshd`. The workspace's per-run public key is installed in
`authorized_keys` with a forced command, so nothing the workspace sends is executed
directly:

```
command="/usr/local/bin/git-policy",no-port-forwarding,no-agent-forwarding,no-pty,no-X11-forwarding ssh-ed25519 AAAA...
```

`git-policy` receives the request in `SSH_ORIGINAL_COMMAND`, and:

1. Parses it into an operation and a repository path, refusing anything that is not exactly
   `git-upload-pack` or `git-receive-pack` with one quoted path argument.
2. Applies policy — push refused unless enabled; repository refused unless it matches the
   allowed set.
3. Logs the decision, the operation and the repository.
4. On success, execs `ssh -i <real key> git@github.com "<command>"`, splicing stdin/stdout
   through unchanged so the git protocol is untouched.

The forced command is what makes this a boundary rather than a convenience: `sshd` never
runs the client's string, and the four `no-*` restrictions remove the ways an SSH channel
can become a general-purpose tunnel.

## Addressing

The workspace's remotes stay as the user wrote them. A system-level gitconfig in the image
rewrites the host:

```
[url "git@git-gateway:"]
	insteadOf = git@github.com:
```

`/etc/gitconfig` rather than `~/.gitconfig`, because the latter is the user's file mounted
read-only by `--git` and must keep carrying only their identity. Both apply; git merges
system, global and repo levels.

## The credential

Two modes, in increasing strength:

| Mode | The key | Passphrase |
| --- | --- | --- |
| key file | mounted read-only into the sidecar | must be unencrypted |
| agent socket | never leaves the host; the socket is mounted into the sidecar | handled by the host agent |

The second is strictly better and handles encrypted keys, which the first cannot: a sidecar
running non-interactively has nothing to answer a passphrase prompt with. Both keep the
credential out of the workspace, which is the property being bought. Start with the key
file, since it is the simpler mount and the one asked for; the agent socket is an additive
change to the same container.

Neither mode gives the workspace anything: the mount lands in `git-gateway`, and the
workspace has no filesystem path to it.

## Flags

| Flag | Effect |
| --- | --- |
| `--git-gateway` | start the sidecar; `git-upload-pack` only (clone, fetch, private read) |
| `--git-gateway=push` | additionally permit `git-receive-pack` |
| `--git-key PATH` | the key to mount into the sidecar (default `~/.ssh/id_ed25519`) |

There is no `--ssh` flag. SSH is the transport, not a mode.

Push is a separate word rather than a separate flag so that the two cannot drift: the value
is the capability, and the default value is the safe one. This mirrors `--allow`, where
naming the group is the whole opt-in.

`--git-gateway` implies neither `--git` nor `--allow github`. It is orthogonal to both: it
needs no gitconfig (the identity is for committing, which is offline) and no squid rule (the
sidecar's egress is its own, not the proxy's).

## What this does not do

- **`gh` and the GitHub API are unaffected.** They speak HTTPS to `api.github.com` and go
  through squid as before, with no credential. Unchanged from the journal.
- **`--teleport` is unaffected**, for the same reason.
- **A permitted operation is still not a permitted target,** until repository scoping is
  configured. `git-receive-pack` enabled with no repository restriction permits a push to
  any repository the key can write.
- **The sidecar's own egress is unfiltered.** It reaches `github.com:22` directly rather
  than through squid, exactly as the proxy reaches the internet directly. It is trusted for
  the same reason: the agent cannot reconfigure it.

## Open questions

1. Flag naming: `--git-gateway[=push]` versus a pair like `--git-fetch` / `--git-push`.
2. Whether repository scoping ships in the first version or follows. The policy hook exists
   either way; the question is whether the default is "any repository the key reaches".
3. Whether `podman-compose` will bring up two sidecars on `caged` without the
   `depends_on` unreliability already worked around for the proxy (`main.rs:296`).
4. Host key verification for the sidecar's outbound hop: a pinned `known_hosts` for
   `github.com` baked into the image, versus `StrictHostKeyChecking=accept-new` on first
   use. Pinning is the stronger answer and the one that fits a container rebuilt from a
   Dockerfile.

## Verification

Unlike the allowlist work, this is testable end to end without credentials:

- `git-policy` is a pure function from `SSH_ORIGINAL_COMMAND` to a decision, and is unit
  tested against both operations, malformed strings, shell metacharacters, and attempts to
  smuggle a second command.
- The workspace's inability to reach the real key is testable by assertion: no mount in the
  generated compose layer names it.
- A fetch of a public repository proves the transport without any credential at all.
