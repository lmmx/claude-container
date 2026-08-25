# claude-container

Run Claude Code in a rootless Podman container with a default-deny egress boundary.

A single Rust binary, built on [usage](https://usage.jdx.dev) for its command line. It
depends on nothing else: a program whose job is to keep an agent inside a box is a poor
place to start pulling in a dependency tree.

Fork of [sethjensen1/claude-container](https://github.com/sethjensen1/claude-container),
itself derived from Anthropic's reference devcontainer. This fork adds the network half:
the workspace has no route to the internet, and reaches Anthropic through a sibling
Squid container that filters on hostname.

Written up in [Containing Claude](https://cog.spin.systems/claude-code-podman).

## Design

```
                   Internet
                       ▲
                       │
                  ┌────┴────┐
                  │  proxy  │   egress network
                  └────▲────┘
                       │
              ┌────────┴────────┐
              │      caged      │   internal: true
              │   Claude Code   │   no default route
              └─────────────────┘
```

The workspace container sits alone on `caged`, an internal network that by construction
cannot leave the host. The proxy container is attached to both `caged` and `egress`, so
it is the only path out, and a single TCP port is all the workspace can reach.

Because the filtering happens in a separate container, nothing Claude Code runs can
modify its own network rules. No `NET_ADMIN`, no `NET_RAW`, no host-side kernel modules.
The setup stays rootless.

## Requirements

- Podman 5.x
- `podman-compose` (`pip install podman-compose`) — the Docker Compose provider does not
  support `--in-pod`
- Rust 1.91+ to build
- Python 3 on the host, for the verification step only

## Install

```shell
cargo install --path .
```

The compose stack, the Dockerfiles and `verify-egress.sh` are compiled into the binary
and written to `~/.cache/claude-container/assets` on each run, so the installed
`claude-container` needs nothing beside it. Point `CLAUDE_CONTAINER_DIR` at a checkout's
`assets/` to use those files instead while changing them.

## First run

Prove that Podman honours `internal: true` before anything else. If this fails, every
control downstream is decoration:

```shell
claude-container --precondition
```

Then:

```shell
claude-container ~/some/project
```

Log in with the code-paste flow — there is no browser in the container. Once logged in,
comment out the two `anthropic_auth` lines in `~/.config/claude-container/squid.conf` so
the allowlist is one hostname. From then on, reach those hosts deliberately and per run
with `--allow anthropic-auth` rather than leaving them open.

That file is seeded from the built-in default on first run and never overwritten, and it
is mounted into the gateway rather than baked into its image — so an edit takes effect on
the next run, with no rebuild.

## Modes

| Command | Network | ACL | Logged |
| --- | --- | --- | --- |
| `claude-container DIR` | caged | Anthropic only | yes |
| `claude-container -n DIR` | caged | all HTTP(S) | yes |
| `claude-container --no-gateway DIR` | host default | none | **no** |
| `claude-container -p 'TEXT' DIR` | as above | as above | as above |

`-n` still routes through the gateway, so non-HTTP traffic (SSH, arbitrary TCP, direct
DNS) remains blocked and every request is recorded. Use it to measure what a task
actually needs before narrowing the allowlist.

`--no-gateway` removes the boundary entirely. Nothing is observed. A bypass mode is an
unobservable mode — that is the trade, and it is why it is not the default.

`-p` runs headless: no TTY, prompt as an argument, exits when done. Combines with any
network mode.

```shell
claude-container -p 'Count the files in this directory, excluding .git. Reply with only the number.' ~/repo
```

## Opening hosts

`api.anthropic.com` is always permitted. Everything else is an opt-in group:

| Group | Opens | For |
| --- | --- | --- |
| `anthropic-auth` | `.claude.ai`, `.claude.com`, `console.anthropic.com` | login, cloud sessions, `--teleport`, `--rc` |
| `github` | `.github.com`, `.githubusercontent.com` | clone, fetch, push, the API, releases |
| `npm` | `.npmjs.org`, `.npmjs.com` | installing packages in the workspace |
| `telemetry` | `.statsig.com`, `statsig.anthropic.com`, `.sentry.io` | what the container otherwise disables |

```shell
claude-container --allow github --allow npm ~/repo
```

The `github`, `npm` and `telemetry` sets are Anthropic's own devcontainer allowlist
(`.devcontainer/init-firewall.sh` in `anthropics/claude-code`), which is the nearest thing
to an authoritative answer for what Claude Code reaches for.

Groups are compiled into a fragment that your `squid.conf` includes, so your file stays
yours and is never rewritten. A `squid.conf` seeded before this feature existed has no
`include` line; the runner detects that and prints the line to add rather than silently
opening nothing.

**A group permits a destination, not an operation.** Squid relays a CONNECT tunnel
opaquely, so `--allow github` permits pushes and gist creation exactly as much as it
permits clones. See [Known limits](#known-limits).

## Git

`--git` mounts `~/.gitconfig` read-only, which is what `git commit` needs and all it
needs — committing is offline. Network git is a separate decision: add `--allow github`.

```shell
claude-container --git ~/repo                     # commit locally, no network
claude-container --git --allow github ~/repo      # and clone/fetch/push
```

The mount is read-only, but read access is the point: if your gitconfig carries a
credential helper or a URL with an embedded token, the agent can read it. The runner says
so before it starts. It is your file and your call, but it should be a call rather than a
surprise.

One file is mounted, and git resolves `include` and `includeIf` against paths that are
not. A configuration keeping its identity behind `[includeIf "gitdir:~/work/"]` therefore
reaches the container without the `user.email` that `git commit` needs, so the runner
names the directive and its line number rather than letting the commit fail inside the
container.

## Probing

When something fails, three causes look identical from the terminal: a host that was
denied, a host that was allowed where the failure was elsewhere, and traffic that never
reached the proxy at all. `--probe` distinguishes them in one command.

```shell
claude-container --probe --teleport=SESSION_ID ~/repo
```

It forces permissive egress and headless mode, runs under a deadline
(`--probe-timeout`, default 60s), tears down, and digests the proxy log:

```
  HOST                                      ALLOWED   DENIED
  api.anthropic.com                               1        0
  claude.ai                                       1        0

  verdict: ALL REQUESTS PERMITTED
```

The verdict that matters most is `NO PROXY TRAFFIC`. It means the client never used the
gateway, so no allowlist change can help — a client ignoring `HTTPS_PROXY`, or a transport
the proxy cannot carry, or an inbound connection that `internal: true` forbids by
construction.

That verdict is qualified by the run's own outcome, and never printed for a failure it
does not fit. A gateway that is no longer running when the log is read reports `GATEWAY
DID NOT START` with squid's output verbatim, because a squid that exited while parsing
its configuration writes a `FATAL:` line and no access lines at all. A command that exited
non-zero in under a second explains an empty log by itself, and the report says so instead
of accusing the client.

`podman logs` has been observed returning nothing for a compose-created proxy that exited
immediately, while returning the same squid's output in full when the container is started
with `podman run` — so `GATEWAY DID NOT START` sometimes arrives with no diagnostic under
it. The report says which case it is rather than pointing at an empty block, and names the
command that reads the cause directly:

```shell
podman run --rm -v ~/.config/claude-container/squid.conf:/etc/squid/squid.conf:ro \
  localhost/claude-container_proxy squid -k parse -f /etc/squid/squid.conf
```

`--probe` mounts the permissive configuration, which carries no `include` line, so it
conflicts with `--allow`: a group named alongside it could not take effect.

### A positive control

`--self-test` replaces the entrypoint with two `curl` requests, one to `api.anthropic.com`
and one to `example.com`, both permitted under the permissive egress a probe mounts.

```shell
claude-container --probe --self-test ~/repo
```

`ALL REQUESTS PERMITTED` naming exactly those two hosts means the gateway, the proxy
environment and the log path all work, which is what makes a probe of a real command
readable. Anything else is the harness rather than a client, because `curl` reads
`HTTPS_PROXY`.

## Directories

The first directory is the workspace. Further directories are mounted alongside it, and
each one can be writable or not, in a single invocation.

| Argument | Mount | Mode |
| --- | --- | --- |
| first positional | `/workspace` | rw — also the compose build context |
| further positionals | `/mnt/<name>` | rw |
| `--ro DIR` (repeatable) | `/mnt/<name>` | ro |
| `--ro-workspace` | `/workspace` | ro |

```shell
# read one tree, write another
claude-container --ro ~/reference ~/notes -p 'Read /mnt/reference, write findings to /workspace/out.md'

# an analysis run that provably cannot modify anything
claude-container --ro-workspace -p 'Summarise the architecture of this repo' ~/repo
```

**Read-only is a property of the mount, not of your files.** The kernel enforces it at
the VFS layer in the container's mount namespace: writes return `EROFS`. Host
permissions, ownership and mtimes are untouched, and your editor keeps writing to that
directory while the container runs.

Two layers are involved and both are needed. `:ro` is the kernel boundary, and holds
against anything the agent spawns. `--add-dir` — which the runner passes for every extra
mount — is the agent-level permission, and without it Claude Code will not look outside
its working directory, so the mount would be invisible. `--add-dir` is advisory and
in-process; `:ro` is not. Neither substitutes for the other.

Extra mounts land at `/mnt/<basename>`, so two directories with the same basename are
rejected rather than silently shadowing each other.

## Claude Code flags

The runner recognises a subset of Claude Code's flags and passes them through:
`-p/--print`, `-c/--continue`, `-r/--resume[=ID]`, `--fork-session`, `--model`,
`--effort`, `--append-system-prompt`, `--output-format`, `--json-schema`, `--debug`,
`--cloud`, `--teleport`, `--rc`. Run `claude-container --help` for the accepted values,
which are checked here: `--effort bogus` is refused before a container starts.

Anything else reaches claude verbatim after `--`:

```shell
claude-container ~/repo -- --max-turns 3 --verbose
```

Everything after `--` is literal, including flags this program also defines — `-- --ro
/etc` sends `--ro /etc` to claude rather than mounting anything.

Unknown flags before `--` are an error. They used to be silently swallowed and treated as
the directory.

`--resume` takes its id with `=`. A session id and a directory are both bare words, so
`-r abc123 ~/repo` cannot be told apart from `-r ~/repo` without asking the filesystem
whether `abc123` happens to exist — which the shell version did, making the parse depend
on the machine it ran on. `-r=abc123 ~/repo` resumes that session; `-r ~/repo` opens the
picker.

`--cloud`, `--teleport` and `--rc` need `claude.ai`: pass `--allow anthropic-auth`. The
runner warns when you combine them with the restricted allowlist. `--rc` may also want
inbound connectivity, which `internal: true` forbids by construction.

`--teleport` takes a session id with `=`, as `--resume` does: Claude Code documents it as
`claude --teleport <session id>`. It also checks preconditions before doing anything — a
dirty git tree, a session that does not exist, a checkout pointing at a different repo —
so a teleport that fails is not necessarily a network problem. Pair it with `--git`, and
use `--probe` to tell the cases apart.

`-n` is the container's, not Claude's — Claude Code uses `-n` for `--name`. Use
`-- --name foo` for that.

## Verifying

The setup starting is not evidence that it works. Start a listener on the host:

```shell
python3 -m http.server 8765
```

Then inside the container:

```shell
verify-egress
```

Two layers are tested separately. `curl` goes through the gateway and tests the
**allowlist**; `/dev/tcp` ignores the gateway and tests the **route**. A correct
allowlist with a route to the internet is not a boundary.

In `-n` mode the "gateway denies X" rows are expected to fail. That is the point — the
same script, opposite expectations, confirms it measures the gateway rather than
assuming it.

It also probes each mount for writability and lists any secret-shaped files under
`/workspace` and `/mnt`. Both are reported rather than scored: a writable mount and a
mounted `.env` may well be what you asked for. The point is that you see them.

That covers the boundary. The runner's own decisions — how the argument line splits,
which directories become mounts, what the generated compose layer says, what the log
header records — are covered by `cargo test`, which needs no podman.

## Egress log

Every gateway session is appended to
`${XDG_STATE_HOME:-~/.local/state}/claude-container/egress.log`, with a header recording
the egress mode, whether the run was headless, and the working directory. Override with
`CLAUDE_EGRESS_LOG`. Header timestamps are UTC, where the shell version used local time
with an offset.

Hosts reached, across all sessions:

```shell
awk '/^=== /{m=$2} $6=="CONNECT"{split($7,a,":"); print a[1]}' \
  ~/.local/state/claude-container/egress.log | sort | uniq -c | sort -rn
```

Squid logs denied requests too, so check the status field to separate *reached for* from
*got through*. A host that was tried and refused is the more interesting of the two.

## Files

The runner is a Rust binary. `src/` is the program; `assets/` is what it embeds and
writes out at run time.

| File | Purpose |
| --- | --- |
| `src/cli.rs` | The flag surface, as a `usage-rs` derive. |
| `src/mounts.rs` | Extra directories: resolution, basename collisions, modes. |
| `src/compose.rs` | Which compose layers apply, and the generated one. |
| `src/podman.rs` | Running podman, and the Ctrl-C handling around it. |
| `src/egress.rs` | The log header, the proxy's logs, teardown. |
| `src/host.rs` | SELinux, cgroup delegation, XDG paths. |
| `src/assets.rs` | Embedding the stack below, and writing it out. |
| `src/allow.rs` | Named host groups and the squid fragment they compile to. |
| `src/probe.rs` | Reading the proxy log back as a verdict. |
| `src/precondition.rs` | `--precondition`: proves `internal: true` is honoured. |
| `assets/compose.yml` | Base: build, mounts, workspace, entrypoint, hardening. |
| `assets/compose.locked.yml` | Adds the internal network, the gateway, proxy env vars. |
| `assets/compose.headless.yml` | Drops the TTY. |
| `assets/Dockerfile.claude` | Workspace image. Node 20, non-root, latest Claude Code. |
| `assets/Dockerfile.proxy` | Gateway image. Alpine, pinned Squid. |
| `assets/squid.conf` | Default allowlist, seeded into `~/.config/claude-container/`. |
| `assets/squid.permissive.conf` | Permit-all, for measurement. |
| `assets/verify-egress.sh` | Tests the allowlist and the route separately. |
| `examples/allow-fragment.rs` | Prints the fragment a selection compiles to, for CI. |
| `.github/workflows/ci.yml` | Tests, clippy, fmt, and `squid -k parse` on the fragment. |

There is no `compose.permissive.yml` any more: the gateway mounts whichever allowlist the
mode selects, so swapping it needs no extra layer.

Config is kept out of your host Claude install: `~/.claude-container.json` and
`~/.claude-container/` are mounted where the container expects `~/.claude.json` and
`~/.claude/`.

## Known limits

- **A permitted destination is not a permitted operation.** Squid matches the hostname in
  the CONNECT line and relays opaque bytes. Anything reachable at `api.anthropic.com`
  remains reachable.
- **The config mount is writable and survives `--rm`.** `settings.json` can hold hooks,
  which are shell commands. The container is not disposable while that mount is writable.
- **`keep-id`** means a container escape lands as your own user rather than a subuid.
- **A read-only mount stops writes, not reads.** Reads are the exfiltration half of the
  threat model. Mounting `~/code` read-only puts every `.env`, `.npmrc` and stray key
  under it in scope, and with `-n` that is a live path out. Mount the specific repo,
  never the parent. `verify-egress` scans the mounted trees for secret-shaped filenames.
- **An opened group is opened for everything.** `--allow github` permits a TLS tunnel to
  GitHub; squid cannot see whether what flows through it is `git fetch`, `git push`, or an
  API call creating a public gist. Operation-level control needs a credential-holding
  sidecar that terminates TLS itself, which this does not yet have.
- **`--git` exposes the file, not just the identity.** The mount is read-only, so the
  agent cannot change your gitconfig — but it can read it, including any credential helper
  or embedded token. The runner warns; it does not refuse.
- **Concurrent sessions share one compose project.** The project name is the constant
  `claude-container`, so two sessions at once share a gateway: the first to exit tears
  down the other's proxy and attributes its traffic to the wrong session in the log. Fix
  is a per-invocation project name, which costs an image rebuild per project; not done
  yet.
- **Only `SIGINT` is handled.** The runner ignores it so that Ctrl-C reaches Claude Code
  and the gateway is still torn down and logged afterwards, which is what the shell
  version got from its `INT` trap. A `SIGTERM` or `SIGKILL` to the runner leaves both the
  proxy and the workspace container running: a terminal closed on an interactive session
  has been observed leaving a workspace container up for as long as the session was
  forgotten, since `--rm` on `podman compose run` only fires on an orderly exit. Clear
  them with
  `podman ps -a --filter label=io.podman.compose.project=claude-container -q | xargs -r podman rm -f`.
- **A dead proxy does not always keep its log.** `podman logs` returns squid's `FATAL:`
  diagnostic for a container started with `podman run`, and has been observed returning
  nothing for the compose-created proxy in the same state, so `GATEWAY DID NOT START` can
  arrive without the cause under it. The verdict is unaffected; only the explanation is
  lost, and the report names the command that recovers it.

## Hardening

The workspace container runs with `cap_drop: [ALL]`, `no-new-privileges`, `pids_limit:
2048`, and a memory cap (`CLAUDE_CONTAINER_MEM`, default 4g, `none` to disable). Setuid
and setgid bits are stripped from the image at build time — inert under `cap_drop: ALL`,
but a latent escalation path if that posture is ever relaxed.

Memory limits are applied by the runner rather than declared in `compose.yml`, because
rootless podman errors out rather than ignoring them when the host has not delegated the
memory controller. The runner probes for that and warns instead of failing.

## Versions

Pinned deliberately, since unpinned installs are the thing a container is meant to
contain:

- `squid=6.9-r0` in `assets/Dockerfile.proxy` (verify against your Alpine tag with
  `apk policy squid`)
- `CLAUDE_CODE_VERSION` in `assets/Dockerfile.claude` is the exception, which is left as latest
  as we accept Claude Code itself as trusted, and isolate it in the container.
