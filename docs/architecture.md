# Architecture: what is trusted, and what is not

This document records *assumptions*, not implementation. It names components and files but
never line numbers, function signatures or file inventories -- those are what go stale, and
they belong in the code that carries them or in a dated `docs/journal/` entry.

The test for whether something belongs here: would it still be true after a rewrite that kept
the same security properties? If yes, it goes here. If it would need editing because a
function moved, it does not.

## The boundary this program draws

One sentence: **an untrusted workspace is given a route to the network that it cannot
reconfigure, and a route to one git host that never puts that host's credential inside it.**

```
        trusted                                              external
   ┌──────────────┐                                    ┌──────────────┐
   │     host     │  real ssh key, ~/.gitconfig,       │ the upstream │
   │              │  known_hosts, the allowlist,        │  github.com  │
   │              │  the flags                          │  or your own │
   └──────┬───────┘                                    └──────▲───────┘
          │ mounts, per run                                   │
          ▼                                                   │
   ┌──────────────┐        ┌──────────────┐                   │
   │  git-gateway │────────│    egress    │───────────────────┘
   │   (sidecar)  │        └──────────────┘                   │
   │  holds the   │        ┌──────────────┐                   │
   │  credential  │        │    proxy     │───────────────────┘
   └──────▲───────┘        └──────▲───────┘
          │                       │
          │   caged (internal: true -- no route out of its own)
          │                       │
   ┌──────┴───────────────────────┴───────┐
   │        claude-auth-workspace         │
   │            untrusted                 │
   └──────────────────────────────────────┘
```

The workspace is on `caged` alone. `caged` is internal, so it has no route out except through
a container that is on both networks. There are exactly two such containers, the proxy and the
gateway, and the workspace can reconfigure neither. That is the whole shape; everything else is
detail about what those two permit.

## Who is trusted

- **The host is trusted.** The credential comes from it. Nothing here defends against a
  compromised host, and no property below survives one.
- **The workspace is not trusted.** Assume the agent inside it reads every file it can reach,
  runs arbitrary commands as its own user, and is actively trying to leave.
- **The gateway is trusted, and is therefore a target.** Moving the credential out of the
  workspace put it somewhere; that somewhere is now the thing worth attacking. Treat the
  sidecar's image, its sshd, and `git-policy` as security-sensitive, not as helpers.
- **The upstream is external.** Its host key is verified by the gateway before any credential
  is offered, and the workspace verifies the gateway's host key in the same way (see
  Hazards). Which key the gateway checks against depends on which upstream: GitHub's is
  keyscanned into the image at build and pinnable by fingerprint, and any other host's comes
  from the *host's* `~/.ssh/known_hosts`, narrowed to that host and mounted per run.
- **The host's `known_hosts` is trusted, as part of trusting the host.** It records keys the
  user accepted on connections this program had no part in, which is what makes it usable as
  the material for a check the workspace cannot influence. Nothing falls back to
  `ssh-keyscan` at run time: that accepts whatever answers on the network at the moment the
  run starts, and calling the result verification would make the check decorative.

## What the gateway guarantees

- The workspace never holds the upstream's credential. It holds a per-run keypair that
  authenticates one hop on an internal network and is worthless anywhere else.
- No session on the gateway becomes a shell, a tunnel, a port forward or an agent socket.
- A request is never forwarded as received. The operation and the repository path are
  validated and the outbound command is rebuilt from them.
- The credential's *authority* is narrowed per run: read or write, and optionally a named set
  of repositories.
- The workspace is never told where the upstream is. Its remotes are rewritten onto the
  sidecar's service name, and for a name only this machine's resolver can answer, the address
  is written into the sidecar's `/etc/hosts` and nowhere the workspace can read.

## What it does not guarantee

- It does not reduce what the key can do on the upstream. Without `--git-repo`, the run
  reaches every repository that key reaches. The allowlist is the only thing that narrows it.
- It does not carry two upstreams. One sidecar holds one key and dials one host, and the url
  rewrite collapses every remote onto the service name, so the destination a request was
  meant for is not recoverable by the time the gate sees it. `--github` and `--git-upstream`
  therefore exclude one another rather than accumulating.
- It does not cover the GitHub API. `--github` also opens `github.com` and `api.github.com` to
  the workspace through the proxy, with no credential attached. That path is governed by
  whether a token is reachable from inside the workspace, not by the gateway.
- It does not protect a credential the workspace can reach by another route. `--git` mounts
  the host `~/.gitconfig`, which may name a credential helper or carry an inline token; the
  runner warns when it does. A warning is not a boundary.

## Structural hazards

These are properties of the design, not bugs to be fixed and forgotten. Anything changing the
components named here should be checked against them.

**A policy field's default is not a safe answer to a missing policy.** The gate reads its
policy from a file written at container start, because sshd hands a session a fresh
environment and compose variables reach pid 1 and stop. The fields disagree about what an
absence means: an unset push flag denies, while an unset repository list means "no allowlist
was configured" and would permit everything. So the gate does not ask any of them first. It
requires an explicit marker that a policy arrived at all, and carries nothing without it. A
field added later inherits whichever direction its own default happens to give it, which is
why that question is settled before any of them are read rather than by each of them.

**There are two ways out, and only one of them is a proxy.** Workspace HTTP goes through squid
and lands in the egress log. Gateway traffic goes out directly and is accounted for only by
`git-policy`'s own decision lines, captured from the sidecar's container log at teardown.
Anything reasoning about "what left the machine" has to read both, and `--probe` currently
reads only the first.

**The gateway's identity is generated, not discovered.** The workspace verifies the sidecar's
host key, which is only possible because the runner generates that key rather than letting the
image build one: a key made before the container starts can be written into the workspace's
`known_hosts` in advance, so there is no first connection to trust. Two things hold this up and
both are load-bearing -- sshd is configured with exactly one `HostKey`, since it offers every
key it holds and a client that pinned one of several would reject the others with a warning
indistinguishable from an attack; and the `known_hosts` entry is spelled `[host]:port`, which
is the only form ssh consults when the port is not 22.

**A name is resolved on one side of the boundary and used on the other.** An mDNS name is
answered by multicast through the host's `nsswitch` stack, and a container has neither that
stack nor a unicast server authoritative for the zone. So the runner resolves the upstream's
name and pins the answer into the sidecar's `/etc/hosts`. Two consequences follow and both
are properties of the design: the answer is as good as this machine's resolver was at the
moment the run started, and it is fixed for the life of the container. The compensating
control is that the host key is checked against an entry keyed by the *name*, so an address
that has moved to another machine fails the check rather than being connected to.

**The proxy is still reached with no authentication.** The workspace trusts whatever answers
to `proxy:3128`. That is the same trust the gateway no longer requires, and it is the weakest
remaining link on `caged`.

**Containment rests on two mechanisms, not three.** The gateway account has a real shell,
because sshd runs a forced command *through* the login shell. What prevents a session from
becoming a shell is the forced command in sshd's configuration and the `command=` restriction
in the generated `authorized_keys`. Both must remain; neither is redundant with a nologin
shell, which only ever made the gate unreachable.

**Dropping all capabilities is load-bearing on details that look cosmetic.** The sidecar runs
under `cap_drop: [ALL]`. Root inside it therefore cannot bind a privileged port, signal a
process it does not own, or change the mode of a file it has given away. The unprivileged port,
and the order of the mode and owner calls in the entrypoint, are consequences of that and not
style choices.

**Files arrive owned by root.** Rootless podman maps the invoking user to root inside a
container, so a host file mounted at 0600 is unreadable by any account the sidecar drops to.
Every credential-shaped file the gate reads has to be made readable by the account that reads
it, and the host's own files are never re-permissioned to achieve that.

## Where to make a change

- The decision the gate makes, and its refusals: `assets/git-policy`, with
  `assets/git-policy-test.sh` beside it. The test suite runs without a container.
- A policy field the gate reads: three files, or it silently reads as absent.
  `assets/compose.gitgateway.yml` sets it, `assets/git-gateway-entrypoint` copies it into the
  policy file because sshd hands a session a fresh environment, and `assets/git-policy` reads
  it back. `assets/git-policy-test.sh` asserts the second and third agree.
- What the sidecar is allowed to be: `assets/Dockerfile.gitgateway`,
  `assets/sshd_gitgateway.conf`, and the service block in `assets/compose.gitgateway.yml`.
- What reaches the sidecar per run, and the per-run keypair: `src/gitgateway.rs`.
- What the workspace may reach over HTTP: `src/allow.rs` and the proxy's configuration.
- Observations about a specific run, including failures: a dated entry in `docs/journal/`,
  written to `docs/JOURNAL.md`'s format.

An invariant that spans two of these belongs in a test that reads both, not in prose. The port
the client dials and the port the sidecar listens on are pinned to each other that way; it is
the pattern to copy when adding another.
