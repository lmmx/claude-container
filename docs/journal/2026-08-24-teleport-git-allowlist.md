# 2026-08-24: Teleport, Git and the Allowlist

Implementing the four things the previous entry sequenced. The plan had been to diagnose
teleport before designing for it; that turned out to be unnecessary, because the
requirements are readable from artifacts that ship publicly.

## How the requirements were obtained

npm is unreachable from this development container (403 from the egress policy), so the
package itself could not be inspected. `anthropics/claude-code` clones over git, and
carries two useful things: a changelog, and Anthropic's own devcontainer firewall.

This is worth recording as a method. The alternative on offer was to guess a squid
configuration, or to build a diagnostic harness first. Reading the shipped artifacts beat
both, and found a defect neither would have.

## The defect

`CHANGELOG.md:434`:

> Added a `/teleport` hint in cloud sessions showing how to continue locally with
> `claude --teleport <session id>`

**Teleport takes a session id. The runner passed it as a bare boolean.** `teleport: bool`
meant `claude_args()` emitted a naked `--teleport` and there was no way to supply an id at
all. `CHANGELOG.md:2778` records that older versions exited *silently* on precondition
errors including "session not found", which matches the reported symptom exactly.

The defect predates the Rust port — the shell version did the same via `REMOTE_FLAGS` —
and the warning printed alongside it ("needs claude.ai, which the restricted allowlist may
not permit") was pointing at the wrong cause.

`teleport` is now `Option<Option<String>>` with `require_equals`, matching `--resume`:
`--teleport=ID` forwards the id, a bare `--teleport` forwards the flag alone.

## Teleport depends on git

Three further changelog entries put git on teleport's critical path:

- `2778` — refuses on a dirty git tree
- `540` — compares the checkout's repo against the session's repo
- `4841` — sets the upstream branch when teleporting from web

So teleport needs a git identity, a remote, and probably a fetch. The container had no
gitconfig, no GitHub in the allowlist and no credentials. Git tier 1 is not a parallel
feature to teleport; it is a prerequisite.

## What was built

### `--teleport[=ID]`

As above. Also `--allow anthropic-auth` replaces the advice to edit `squid.conf` by hand
for the remote surfaces.

### `--git`

Mounts `~/.gitconfig` read-only at `/home/node/.gitconfig`, emitted through the generated
override like the other conditional mounts. Only when the file exists: podman creates a
*directory* at a missing bind-mount source, which would leave the user with a
`~/.gitconfig` directory git then refuses to read — the same trap already documented for
`.claude.json`.

The mount is read-only, which stops writes and does nothing about reads, and a gitconfig
is not always just an identity. `host::gitconfig_credential_warnings` reports a configured
credential helper or a URL with embedded credentials before the run starts. It warns
rather than refuses: it is the user's file.

### `--allow <group>`

Named groups compiled to a squid fragment: `anthropic-auth`, `github`, `npm`, `telemetry`.
`api.anthropic.com` remains unconditional.

The `github`, `npm` and `telemetry` sets are Anthropic's own devcontainer allowlist
(`.devcontainer/init-firewall.sh`), which is the nearest thing to an authoritative answer.
That list notably contains no `claude.ai`: it predates or does not cover cloud sessions,
which is why `anthropic-auth` is this project's own group rather than theirs.

Mechanics: `squid.conf` belongs to the user and is never rewritten, so groups go into a
generated `allow.conf` that the baseline `include`s. Placement matters — the include sits
after the ACL definitions and before the `http_access deny` rules, or its allows would
never be reached. The fragment is written on every run even when empty, because squid
fails to start on a missing include. A `squid.conf` seeded before this existed has no
include line, so the runner detects that and prints the line to add: silently opening
nothing while reporting the groups as active is the worst available outcome.

Group names become ACL names with hyphens replaced, since squid ACL names cannot contain
them. There is a test for that, and one asserting the CLI's `choices` list and the table in
`allow.rs` have not drifted apart.

### `--probe`

Forces permissive egress and headless mode, runs under a deadline, tears down, and digests
the proxy log into one of three verdicts:

| Verdict | Means |
| --- | --- |
| `SOME REQUESTS WERE DENIED` | named hosts were refused |
| `ALL REQUESTS PERMITTED` | the network was not the cause |
| `NO PROXY TRAFFIC` | the client never used the gateway at all |

The third is why this exists. It is invisible from inside the container, trivially misread
as a firewall problem, and no allowlist edit can ever fix it.

`std` has no timed wait, so `podman::wait_with_timeout` polls `try_wait` — a probe whose
command hangs on input is exactly the failure it should characterise, so it must still
produce a report.

## Testing

51 tests, none needing podman. The log parser is a pure function over squid's native
format and is tested against tunnels, denials, mixed traffic, and squid's own startup
chatter sharing the stream (which must not be mistaken for requests).

End-to-end was exercised against a stub `podman`, asserting the forwarded command line,
the generated override, and the emitted fragment.

## Not verified

This section is superseded in part by `2026-08-24-probe-hardening.md`, which catalogues
eight defects in the code this entry describes — among them that `--probe` reports a squid
that exited during configuration parsing as a client that ignored `HTTPS_PROXY`, so the
first real run recommended below returns a verdict that names the wrong cause.

Nothing here has run against a real podman or a real Claude Code. Specifically unverified:

- that `--teleport=ID` is accepted as spelled (inferred from a changelog, not observed)
- whether the id is required or optional in the installed version
- that the generated fragment parses — no squid binary here to check it with
- which hosts a cloud session actually contacts, which is what `--probe` is for

The first real run should be `claude-container --probe --git --teleport=<id> ~/repo`.
