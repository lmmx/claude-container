# 2026-08-24: Git, Teleport and Sessions

Three proposals, considered before building any of them: git support, teleport support, and an
interactive session interface possibly built on a durable execution framework. The proposals
arrived framed as "git is a squid config change, and teleport likewise". That framing holds for
one of them.

## Git

### What a squid flag actually buys

Mechanically the flag is trivial — `acl github dstdomain github.com` and an `http_access allow`.
The question is what that permits, and the answer is governed by a limit this project already
documents:

> A permitted destination is not a permitted operation. Squid matches the hostname in the CONNECT
> line and relays opaque bytes.

Allowlisting `github.com` therefore does not grant "git". It grants *all of github.com over TLS*,
because the proxy cannot see inside a CONNECT tunnel. `git fetch`, `git push`, and an HTTP POST
creating a public gist containing `/workspace/.env` are the same event to squid: a tunnel to
`github.com:443`.

**There is no read-only git obtainable from a hostname allowlist.** Any design that assumes
otherwise is mistaken about what the gateway can see.

### Credentials are the larger half

Public clone and fetch need no credential. Private read, and any push, need a token inside the
workspace container — where the agent can read it, and where the tunnel just opened is a route
out. The two compound: a token plus an open `github.com` means the agent can push anywhere that
token reaches, and squid records only that a tunnel existed.

`git` and `gh` are both already installed in the image (assets/Dockerfile.claude:7,13). Neither has
a network path or a credential today. `gh` additionally needs `api.github.com`, a separate host
from `github.com`; git LFS needs a third. A single `--git` flag hides more hosts than it looks.

### Tiers

These differ enough in risk that they should not share one flag:

| Tier | Capability | Needs | Boundary change |
| --- | --- | --- | --- |
| 1 | Local git: commit, branch, rebase, log, diff | `~/.gitconfig` mounted ro | none |
| 2 | Public clone and fetch | allowlist `github.com` | destination opened |
| 3 | Private read, push | tier 2 + a token in the container | destination and credential |

Tier 1 needs no network at all, and is currently **broken rather than absent**: compose.yml mounts
`.claude.json`, `.claude`, the workspace and `verify-egress.sh`, and nothing else, so there is no
git identity in the container and `git commit` fails on it. Committing is most of what an agent
does with git in a bind-mounted workspace; the host can push afterwards, under human review, with
the boundary fully intact. This is the cheapest real win available and it changes no threat model.

### If push is genuinely wanted

The honest mechanism is not squid. It is a **second sidecar on `caged`**, the same shape as the
proxy:

- The workspace talks plain HTTP to it and holds no credential.
- The sidecar holds the token and speaks HTTPS to GitHub.
- Because it terminates TLS itself, it can filter on git's smart-HTTP service — `git-upload-pack`
  is fetch, `git-receive-pack` is push — and refuse the latter unless explicitly enabled.
- Its log records repositories and refs rather than opaque bytes.
- The agent cannot reconfigure it, for the same reason it cannot reconfigure the proxy.

This is the only route to operation-level control that keeps the credential out of the workspace.
Cost: a new component, and it covers git alone — not `gh`, not the API.

The squid-native alternative is SSL-bump, which requires trusting a MITM CA inside the container.
Rejected: it buys operation-level control by giving the proxy the ability to read the Anthropic API
traffic too, which is a worse position than the one it fixes.

### Config mechanics

`squid.conf` now belongs to the user (`~/.config/claude-container/squid.conf`, seeded once, never
overwritten). A `--git` flag must not rewrite it. Squid's `include` directive means per-run opt-in
host groups can be emitted into a generated fragment alongside the generated compose override,
leaving the user's file as the base it extends.

## Teleport

The proposal assumed this is also an allowlist problem. That should be tested before anything is
built, because the evidence available so far points elsewhere.

`assets/squid.conf` ships with `claude.ai`, `platform.claude.com` and `console.anthropic.com`
**allowed** — the `anthropic_auth` line is uncommented until the user comments it out after first
login. So a teleport attempt on a default config was not blocked by the allowlist reaching
`claude.ai`.

Candidate causes, none of which a `dstdomain` line fixes:

- a host not yet allowed (this one it does fix)
- a WebSocket or similar transport whose client does not honour `HTTPS_PROXY` — Node's global
  `fetch`/undici does not read proxy environment variables by default, and neither do most
  WebSocket clients without an explicit agent
- inbound connectivity, which `internal: true` forbids by construction

### The discriminator

The egress log already distinguishes these. Run permissive, where everything is allowed and
everything is recorded:

```shell
claude-container -n --teleport ~/repo
```

| What the log shows | Diagnosis | Fix |
| --- | --- | --- |
| a denied CONNECT | allowlist | add the host — the original instinct |
| CONNECTs succeeding, teleport still failing | not the network | protocol or inbound; squid cannot help |
| nothing at all | traffic never reached the proxy | client-side proxy support; no allowlist edit will ever fix it |

The third outcome is the most likely and the most important, because it is the one where adding a
flag accomplishes nothing. `--debug=api` is already wired and worth running alongside.

**No teleport work should start until this has been run.** It costs minutes and determines whether
there is a feature here at all.

## Sessions

Two separable things were bundled together under "an interactive interface, so I can have a session
and resume it".

### Resume already works

`~/.claude-container` is a persistent host mount, so session history outlives `--rm`. `-c` and
`-r=ID` already resume it. If this was the requirement, it is met — worth confirming against the
real thing before building anything on the assumption that it is not.

### Detach and reattach is a different thing

If the requirement is to close a laptop and return to a still-running session, that is a container
lifecycle change — `up -d` plus attach, or a multiplexer inside the container — not a workflow
engine. It is a reasonable thing to want and it is small.

### Durable execution is the wrong tool

Durable execution frameworks exist for long-running, failure-prone, multi-step distributed
workflows needing retries, replay and durable intermediate state. This workflow is: start the
proxy, run one foreground process, tear down. The state that matters already lives in two bind
mounts and survives independently of the runner.

Adding such a framework would introduce a daemon, a datastore and a substantial dependency tree to
a tool whose stated position is one dependency and no daemon. That is not merely overkill; it
contradicts the argument the project makes about itself.

### A TUI enables nothing

The proposal's causal claim — that an interactive interface is *the way to enable* git and teleport
— does not hold. Both are blocked by network reachability and credentials. A picker moves neither.
The risk is building the interface and finding both features still broken underneath it.

A session picker reading the projects directory is a perfectly good small feature. It should be
judged on its own merits, separately, and later.

## Sequence

Step 1 is superseded by `2026-08-24-teleport-git-allowlist.md`, which obtained teleport's
requirements from `anthropics/claude-code`'s shipped changelog instead of from a diagnostic
run — reading the artifact found a defect in this repository's argv construction that a
network diagnosis would not have surfaced, because the defect was not in the network.

1. **Diagnose teleport** with `-n` and the egress log. Decides whether idea two exists.
2. **Git tier 1** — mount `~/.gitconfig` read-only so local commits work. No boundary change.
3. **Decide git networking on evidence** — allowlist if public read suffices; sidecar if push is
   wanted without handing the agent a token.
4. **Session picker or detach/reattach**, if still wanted, on its own merits.

## Open questions

- What "session" means in idea three: resume (done), detach/reattach (small), or something larger
  that would change this assessment.
- Whether private-repo read is needed, which collapses tier 2 into tier 3 and forces the sidecar
  question immediately.
- Whether `gh` should be in scope at all, or removed from the image if it will never have a path.
